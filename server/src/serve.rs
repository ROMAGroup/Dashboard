//! Takes connections and gives them to the app, with a limit on everything a
//! client could otherwise hold for ever: how many connections, how long a
//! request's head takes to arrive, how long an answer waits to be read. And
//! it stops cleanly: what runs may finish, up to a deadline. `share` does the
//! same for requests, since behind a proxy all connections are the proxy's.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper::body::{Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use socket2::SockRef;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::{Instant, Sleep};
use tower::Service;

use crate::AppState;
use crate::auth::{client_ip, wide_network};
use crate::error::AppError;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub connections: usize,
    /// From one network. `None` behind a proxy, where all come from there.
    pub per_network: Option<usize>,
    /// For a request's head to arrive, and between two requests.
    pub head: Duration,
    /// For the client to take the next `LEAST_READ` bytes of an answer.
    pub unread: Duration,
    /// For running requests to finish after being told to stop.
    pub drain: Duration,
}

impl Limits {
    pub fn new(behind_proxy: bool) -> Self {
        Limits {
            connections: 512,
            per_network: (!behind_proxy).then_some(EACH),
            // A proxy sends heads whole and keeps its connections for the
            // next request: Caddy for two minutes. It must be the one to
            // close them, or a request on its way meets a closed door.
            head: Duration::from_secs(if behind_proxy { 150 } else { 15 }),
            unread: Duration::from_secs(30),
            drain: Duration::from_secs(20),
        }
    }
}

/// Most connections, and most requests at once, from one network.
const EACH: usize = 100;
const LEAST_READ: usize = 16 * 1024;
/// What the system may hold of an answer. It asks for more once about a third
/// is gone, so with its own choice (megabytes) someone who reads steadily but
/// slowly looks the same as someone who doesn't.
const SEND_BUFFER: usize = 128 * 1024;
/// A request's head, or the part of an answer being written.
const BUFFER: usize = 64 * 1024;

/// Tells everything that runs in the background that the server is stopping.
#[derive(Clone)]
pub struct Stopping(Arc<watch::Sender<bool>>);

impl Default for Stopping {
    fn default() -> Self {
        Stopping(Arc::new(watch::Sender::new(false)))
    }
}

impl Stopping {
    pub fn start(&self) {
        self.0.send_replace(true);
    }
    pub fn started(&self) -> bool {
        *self.0.borrow()
    }
    pub async fn wait(&self) {
        // The sender lives as long as `self`, so this can't fail.
        let _ = self.0.subscribe().wait_for(|s| *s).await;
    }
}

/// What the machine sends to ask the server to stop: Ctrl-C, SIGTERM (systemd
/// and containers), or on Windows closing the window and shutting down.
pub struct StopSignals {
    #[cfg(unix)]
    of: [tokio::signal::unix::Signal; 2],
    #[cfg(windows)]
    of: (
        tokio::signal::windows::CtrlC,
        tokio::signal::windows::CtrlClose,
        tokio::signal::windows::CtrlShutdown,
    ),
}

impl StopSignals {
    /// From here on a signal doesn't end the program by itself.
    pub fn listen() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let of = [
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
            ];
            Ok(StopSignals { of })
        }
        #[cfg(windows)]
        {
            use tokio::signal::windows::{ctrl_c, ctrl_close, ctrl_shutdown};
            let of = (ctrl_c()?, ctrl_close()?, ctrl_shutdown()?);
            Ok(StopSignals { of })
        }
    }

    pub async fn next(&mut self) {
        #[cfg(unix)]
        {
            let [int, term] = &mut self.of;
            tokio::select! {
                _ = int.recv() => {}
                _ = term.recv() => {}
            }
        }
        #[cfg(windows)]
        tokio::select! {
            _ = self.of.0.recv() => {}
            _ = self.of.1.recv() => {}
            _ = self.of.2.recv() => {}
        }
    }
}

/// How many connections, or requests, each network holds.
#[derive(Default)]
struct PerNetwork(Mutex<HashMap<String, usize>>);

struct Held {
    all: Arc<PerNetwork>,
    from: String,
}

impl PerNetwork {
    fn hold(self: &Arc<Self>, from: String, max: usize) -> Option<Held> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let n = map.entry(from.clone()).or_default();
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Held {
            all: self.clone(),
            from,
        })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut map = self.all.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = map.get_mut(&self.from) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.from);
            }
        }
    }
}

/// Shares the server out between everyone's requests.
pub struct Crowd {
    places: Arc<Semaphore>,
    networks: Arc<PerNetwork>,
    each: usize,
    /// For a request's body to arrive.
    body: Duration,
    /// Whether the log has said that a proxy seems to be in front.
    told: AtomicBool,
}

impl Default for Crowd {
    fn default() -> Self {
        // Fewer than there may be connections: the rest are for being told
        // "busy", and for whoever watches the server.
        Crowd::new(448, EACH, Duration::from_secs(15))
    }
}

impl Crowd {
    pub fn new(at_once: usize, each: usize, body: Duration) -> Self {
        Crowd {
            places: Arc::new(Semaphore::new(at_once)),
            networks: Arc::default(),
            each,
            body,
            told: AtomicBool::new(false),
        }
    }

    /// Requests that hold a place now.
    pub fn held(&self) -> usize {
        let networks = self.networks.0.lock().unwrap_or_else(|p| p.into_inner());
        networks.values().sum()
    }
}

/// Middleware: a request holds a place until its answer is read. One network
/// can't have them all, and an unfinished body gives its place back soon.
pub async fn share(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let crowd = &state.crowd;
    let trust = state.config.trust_proxy;
    if !trust
        && req.headers().contains_key("x-forwarded-for")
        && !crowd.told.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "A request came with X-Forwarded-For, and DASHBOARD_TRUST_PROXY is off. If your own proxy sent it, turn that on: until then everyone behind the proxy counts as one visitor, for wrong passwords too."
        );
    }
    // What watches the server must hear from it, however full it is.
    if matches!(req.uri().path(), "/api/health" | "/api/ready") {
        return next.run(req).await;
    }
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>();
    let ip = client_ip(req.headers(), peer.map(|p| p.0.ip()), trust);
    let network = ip.map(wide_network).unwrap_or_default();
    let (Some(held), Ok(place)) = (
        crowd.networks.hold(network, crowd.each),
        crowd.places.clone().try_acquire_owned(),
    ) else {
        return AppError::Busy.into_response();
    };
    let end = Some(Box::pin(tokio::time::sleep(crowd.body)));
    let req = req.map(|body| Body::new(Passing::new(body, end, None)));
    let res = next.run(req).await;
    res.map(|body| Body::new(Passing::new(body, None, Some((held, place)))))
}

/// A body that must end in time, or that holds a place until it does.
struct Passing {
    body: Body,
    end: Option<Pin<Box<Sleep>>>,
    #[allow(dead_code, reason = "held, and given back when dropped")]
    place: Option<(Held, OwnedSemaphorePermit)>,
    /// What is left of a large piece. Handed on whole, it would be out of
    /// sight, and its place free, long before anyone read it.
    left: Bytes,
}

impl Passing {
    fn new(
        body: Body,
        end: Option<Pin<Box<Sleep>>>,
        place: Option<(Held, OwnedSemaphorePermit)>,
    ) -> Self {
        Passing {
            body,
            end,
            place,
            left: Bytes::new(),
        }
    }
}

impl HttpBody for Passing {
    type Data = Bytes;
    type Error = axum::BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        // The time first: bytes that keep trickling in don't stop it.
        if let Some(end) = &mut self.end
            && end.as_mut().poll(cx).is_ready()
        {
            let late = io::Error::from(io::ErrorKind::TimedOut);
            return Poll::Ready(Some(Err(late.into())));
        }
        if self.left.is_empty() {
            let frame = match ready!(Pin::new(&mut self.body).poll_frame(cx)) {
                Some(Ok(frame)) => frame,
                Some(Err(e)) => return Poll::Ready(Some(Err(e.into_inner()))),
                None => return Poll::Ready(None),
            };
            match frame.into_data() {
                Ok(data) => self.left = data,
                Err(trailers) => return Poll::Ready(Some(Ok(trailers))),
            }
        }
        let n = self.left.len().min(BUFFER);
        Poll::Ready(Some(Ok(Frame::data(self.left.split_to(n)))))
    }

    fn is_end_stream(&self) -> bool {
        self.left.is_empty() && self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let (inner, left) = (self.body.size_hint(), self.left.len() as u64);
        let mut hint = SizeHint::new();
        hint.set_lower(inner.lower() + left);
        if let Some(most) = inner.upper() {
            hint.set_upper(most + left);
        }
        hint
    }
}

/// Whether this one client left before it was let in. Any other failure to
/// accept is the machine's, out of file descriptors say.
fn left_early(e: &io::Error) -> bool {
    use io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
    matches!(
        e.kind(),
        ConnectionAborted | ConnectionRefused | ConnectionReset
    )
}

/// Serves `app` until `stopping`, then lets running requests finish. Returns
/// whether all of them did.
pub async fn run(listener: TcpListener, app: Router, limits: Limits, stopping: Stopping) -> bool {
    let places = Arc::new(Semaphore::new(limits.connections));
    let networks = Arc::new(PerNetwork::default());
    let graceful = GracefulShutdown::new();
    let mut open = tokio::task::JoinSet::new();
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(limits.head)
        .max_buf_size(BUFFER);
    let mut last_warning: Option<Instant> = None;
    loop {
        let (stream, peer) = tokio::select! {
            () = stopping.wait() => break,
            Some(_) = open.join_next() => continue,
            accepted = listener.accept() => match accepted {
                Ok(a) => a,
                Err(e) if left_early(&e) => continue,
                Err(e) => {
                    // Others must finish first.
                    tracing::error!(%e, "can't accept a connection");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            },
        };
        let held = limits
            .per_network
            .map(|max| networks.hold(wide_network(peer.ip()), max));
        let (Ok(place), false) = (
            places.clone().try_acquire_owned(),
            matches!(held, Some(None)),
        ) else {
            if last_warning.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                last_warning = Some(Instant::now());
                tracing::warn!("too many connections; turning new ones away");
            }
            continue; // dropping the stream closes it
        };
        let _ = stream.set_nodelay(true);
        let _ = SockRef::from(&stream).set_send_buffer_size(SEND_BUFFER);
        let app = app.clone();
        let service = service_fn(move |mut req: hyper::Request<Incoming>| {
            req.extensions_mut().insert(ConnectInfo::<SocketAddr>(peer));
            app.clone().call(req)
        });
        let io = TokioIo::new(Unread::new(stream, limits.unread));
        let connection = graceful.watch(http.serve_connection(io, service));
        open.spawn(async move {
            // An error here is the client's: it left, or was cut off.
            let _ = connection.await;
            drop((place, held));
        });
    }
    drop(listener);
    let finished = tokio::time::timeout(limits.drain, async {
        graceful.shutdown().await;
        while open.join_next().await.is_some() {}
    })
    .await
    .is_ok();
    open.shutdown().await;
    finished
}

/// A connection that ends when the client stops reading its answer.
struct Unread<S> {
    stream: S,
    limit: Duration,
    /// Running since the client last took enough.
    timer: Pin<Box<Sleep>>,
    waiting: bool,
    taken: usize,
}

impl<S> Unread<S> {
    fn new(stream: S, limit: Duration) -> Self {
        Unread {
            stream,
            limit,
            timer: Box::pin(tokio::time::sleep(limit)),
            waiting: false,
            taken: 0,
        }
    }

    fn check(
        &mut self,
        cx: &mut Context<'_>,
        wrote: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        match wrote {
            Poll::Pending => {
                if !self.waiting {
                    self.waiting = true;
                    self.taken = 0;
                    self.timer.as_mut().reset(Instant::now() + self.limit);
                }
                ready!(self.timer.as_mut().poll(cx));
                Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
            }
            Poll::Ready(Ok(n)) => {
                self.taken += n;
                if self.taken >= LEAST_READ {
                    self.waiting = false;
                }
                Poll::Ready(Ok(n))
            }
            failed => failed,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Unread<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Unread<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.check(cx, wrote)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.check(cx, wrote)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Asked for once all that was buffered is written.
        self.waiting = false;
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;

    const LIMIT: Duration = Duration::from_millis(300);

    fn pipe(holds: usize) -> (Unread<tokio::io::DuplexStream>, tokio::io::DuplexStream) {
        let (ours, theirs) = tokio::io::duplex(holds);
        (Unread::new(ours, LIMIT), theirs)
    }

    async fn write(to: &mut Unread<tokio::io::DuplexStream>, all: &[u8]) -> io::Result<()> {
        let mut left = all;
        while !left.is_empty() {
            let n = poll_fn(|cx| Pin::new(&mut *to).poll_write(cx, left)).await?;
            left = &left[n..];
        }
        poll_fn(|cx| Pin::new(&mut *to).poll_flush(cx)).await
    }

    async fn read(from: &mut tokio::io::DuplexStream, n: usize) {
        let mut buf = vec![0; n];
        let mut buf = ReadBuf::new(&mut buf);
        while buf.remaining() > 0 {
            let more = poll_fn(|cx| Pin::new(&mut *from).poll_read(cx, &mut buf));
            more.await.unwrap();
        }
    }

    /// Each answer has its own time: what was left of the last one's, or the
    /// quiet between two, doesn't count.
    #[tokio::test]
    async fn an_answer_that_was_taken_starts_the_time_again() {
        let (mut out, mut client) = pipe(1000);
        for _ in 0..3 {
            let reading = tokio::spawn(async move {
                tokio::time::sleep(LIMIT / 3).await;
                read(&mut client, 3000).await;
                client
            });
            write(&mut out, &[0; 3000]).await.expect("cut off");
            client = reading.await.unwrap();
            tokio::time::sleep(LIMIT + LIMIT / 3).await;
        }
    }

    /// Taking a few bytes now and then isn't reading.
    #[tokio::test]
    async fn a_trickle_does_not_hold_an_answer() {
        let (mut out, mut client) = pipe(1000);
        let reading = tokio::spawn(async move {
            for _ in 0..60 {
                read(&mut client, 100).await;
                tokio::time::sleep(LIMIT / 10).await;
            }
        });
        let e = write(&mut out, &[0; 100_000]).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        reading.abort();
    }

    #[test]
    fn a_client_that_left_is_not_the_machines_trouble() {
        for (kind, left) in [
            (io::ErrorKind::ConnectionAborted, true),
            (io::ErrorKind::ConnectionReset, true),
            (io::ErrorKind::OutOfMemory, false),
        ] {
            assert_eq!(left_early(&kind.into()), left);
        }
        // EMFILE: accepting again at once would only spin.
        assert!(!left_early(&io::Error::from_raw_os_error(24)));
    }

    #[test]
    fn a_proxy_closes_its_connections_itself() {
        let behind = Limits::new(true);
        assert!(behind.head > Duration::from_secs(120));
        assert_eq!(behind.per_network, None);
        assert!(Limits::new(false).head <= Duration::from_secs(15));
    }
}
