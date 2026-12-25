//! The accept loop against clients that never finish, over real sockets, and
//! the real program told to stop.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use dashboard_server::config::Config;
use dashboard_server::serve::{Crowd, Limits, Stopping, run, share};
use dashboard_server::{AppState, router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(300);
/// Longer than anything here should take, shorter than `LONG`.
const SOON: Duration = Duration::from_secs(20);
const BIG: usize = 64 * 1024 * 1024;

fn limits() -> Limits {
    Limits {
        connections: 50,
        per_network: None,
        head: LONG,
        unread: LONG,
        drain: LONG,
    }
}

struct Server {
    at: SocketAddr,
    stopping: Stopping,
    done: JoinHandle<bool>,
    /// Requests being worked on.
    busy: Arc<AtomicUsize>,
}

async fn start(limits: Limits) -> Server {
    let busy = Arc::new(AtomicUsize::new(0));
    let b = busy.clone();
    let slow = move || {
        let b = b.clone();
        async move {
            b.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(SHORT).await;
            "slow answer"
        }
    };
    let app = Router::new()
        .route(
            "/",
            get(|ConnectInfo(a): ConnectInfo<SocketAddr>| async move { a.ip().to_string() }),
        )
        .route("/big", get(|| async { vec![b'x'; BIG] }))
        .route("/slow", get(slow))
        .route("/never", get(std::future::pending::<()>));
    let s = serve(app, limits).await;
    Server { busy, ..s }
}

async fn serve(app: Router, limits: Limits) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let stopping = Stopping::default();
    let done = tokio::spawn(run(listener, app, limits, stopping.clone()));
    Server {
        at,
        stopping,
        done,
        busy: Arc::default(),
    }
}

impl Server {
    async fn send(&self, text: &str) -> TcpStream {
        let mut c = TcpStream::connect(self.at).await.unwrap();
        c.write_all(text.as_bytes()).await.unwrap();
        c
    }

    async fn ask(&self, path: &str) -> String {
        let head = format!("GET {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
        String::from_utf8(rest(self.send(&head).await).await).unwrap()
    }
}

/// Reads until the server ends the connection, which it must do soon.
async fn rest(mut c: TcpStream) -> Vec<u8> {
    let mut all = vec![];
    let read = tokio::time::timeout(SOON, c.read_to_end(&mut all));
    let _ = read.await.expect("still open"); // a reset counts as ended
    all
}

#[tokio::test]
async fn a_request_that_never_finishes_arriving_is_dropped() {
    let s = start(Limits {
        head: SHORT,
        ..limits()
    })
    .await;
    for half in ["", "GET / HTTP/1.1\r\nhost: x\r\nx-a: "] {
        assert_eq!(rest(s.send(half).await).await, b"", "{half:?}");
    }
    // One left open after its answer too.
    let answer = rest(s.send("GET / HTTP/1.1\r\nhost: x\r\n\r\n").await).await;
    assert!(answer.starts_with(b"HTTP/1.1 200") && answer.ends_with(b"127.0.0.1"));
}

#[tokio::test]
async fn an_answer_nobody_reads_is_dropped_and_a_slow_reader_is_not() {
    let s = start(Limits {
        unread: SHORT,
        ..limits()
    })
    .await;
    let ask = "GET /big HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
    let mut slow = s.send(ask).await;
    let stuck = s.send(ask).await;
    let mut buf = vec![0; 1024 * 1024];
    let mut got = 0;
    // Well past the limit in all, and never past it between two reads.
    for _ in 0..20 {
        slow.read_exact(&mut buf).await.unwrap();
        got += buf.len();
        tokio::time::sleep(SHORT / 6).await;
    }
    got += rest(slow).await.len();
    assert!(got > BIG, "{got}");
    let got = rest(stuck).await.len();
    assert!(got < BIG, "all {got} bytes were kept for it");
}

/// Slow, but far above what is asked for. The system must not hold so much of
/// the answer that nobody sees it is read.
#[tokio::test]
async fn a_slow_but_steady_reader_is_not_cut_off() {
    let s = start(Limits {
        unread: Duration::from_secs(1),
        ..limits()
    })
    .await;
    let mut c = s
        .send("GET /big HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n")
        .await;
    let mut buf = vec![0; 64 * 1024];
    let mut got = 0;
    for _ in 0..30 {
        c.read_exact(&mut buf).await.expect("cut off");
        got += buf.len();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    got += rest(c).await.len();
    assert!(got > BIG, "{got}");
}

#[tokio::test]
async fn connections_are_limited_in_all_and_per_network() {
    let all = Limits {
        connections: 3,
        ..limits()
    };
    let each = Limits {
        per_network: Some(3),
        ..limits()
    };
    for l in [all, each] {
        let s = start(l).await;
        let mut held = vec![];
        for _ in 0..3 {
            let mut c = s.send("GET / HTTP/1.1\r\nhost: x\r\n\r\n").await;
            assert!(c.read(&mut [0; 9]).await.unwrap() > 0);
            held.push(c);
        }
        assert_eq!(rest(TcpStream::connect(s.at).await.unwrap()).await, b"");
        held.pop();
        // Its place is free as soon as the server notices.
        let again = async {
            loop {
                let mut c = TcpStream::connect(s.at).await.unwrap();
                let sent = c.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").await;
                if sent.is_ok() && matches!(c.read(&mut [0; 9]).await, Ok(9)) {
                    return;
                }
            }
        };
        tokio::time::timeout(SOON, again).await.expect("no place");
    }
}

#[tokio::test]
async fn stopping_finishes_what_runs_and_takes_nothing_new() {
    let s = Arc::new(start(limits()).await);
    let idle = s.send("GET / HTTP/1.1\r\nhost: x\r\n\r\n").await;
    let running = {
        let s = s.clone();
        tokio::spawn(async move { s.ask("/slow").await })
    };
    while s.busy.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    s.stopping.start();
    assert!(running.await.unwrap().ends_with("slow answer"));
    // Not held up by a connection that asks for nothing.
    assert!(rest(idle).await.starts_with(b"HTTP/1.1 200"));
    assert!(TcpStream::connect(s.at).await.is_err());
    let s = Arc::into_inner(s).unwrap();
    assert!(s.done.await.unwrap(), "said something was cut off");
}

#[tokio::test]
async fn stopping_does_not_wait_for_ever() {
    let s = start(Limits {
        drain: SHORT,
        ..limits()
    })
    .await;
    let never = s.send("GET /never HTTP/1.1\r\nhost: x\r\n\r\n").await;
    tokio::time::sleep(SHORT).await;
    s.stopping.start();
    let finished = tokio::time::timeout(SOON, s.done).await.expect("hangs");
    assert!(!finished.unwrap());
    assert_eq!(rest(never).await, b"");
}

/// The app behind a proxy, which says who asks. One stranger's half-sent
/// requests are as many as one browser's, and end.
struct Shared {
    s: Server,
    state: AppState,
}

impl Shared {
    async fn new(crowd: Crowd) -> Self {
        let mut config = Config::for_tests();
        config.trust_proxy = true;
        let mut state = AppState::new(config).unwrap();
        state.crowd = Arc::new(crowd);
        let app = router(state.clone());
        let s = serve(
            app,
            Limits {
                connections: 512,
                ..limits()
            },
        )
        .await;
        Shared { s, state }
    }

    /// Begins a sign-in and never ends it.
    async fn half(&self, from: &str) -> TcpStream {
        let head = format!(
            "POST /api/auth/login HTTP/1.1\r\nhost: x\r\nx-forwarded-for: {from}\r\nx-roma-request: 1\r\ncontent-type: application/json\r\ncontent-length: 900\r\n\r\n{{"
        );
        self.s.send(&head).await
    }

    async fn get(&self, from: &str, path: &str) -> String {
        let head = format!(
            "GET {path} HTTP/1.1\r\nhost: x\r\nx-forwarded-for: {from}\r\nconnection: close\r\n\r\n"
        );
        String::from_utf8(rest(self.s.send(&head).await).await).unwrap()
    }

    async fn until_held(&self, n: usize) {
        let held = async {
            while self.state.crowd.held() < n {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let done = tokio::time::timeout(SOON, held).await;
        done.unwrap_or_else(|_| panic!("{} of {n}", self.state.crowd.held()));
    }
}

const PAGE: &str = "/api/setup";

#[tokio::test]
async fn one_stranger_cannot_take_every_place_behind_a_proxy() {
    let s = Shared::new(Crowd::default()).await;
    let mut held = vec![];
    // One customer's networks count as one.
    for i in 0..512 {
        held.push(s.half(&format!("2001:db8:5:{i:x}::1")).await);
    }
    s.until_held(100).await;
    let ok = "HTTP/1.1 200";
    assert!(s.get("192.0.2.1", PAGE).await.starts_with(ok));
    assert!(s.get("192.0.2.1", "/api/health").await.starts_with(ok));
    assert_eq!(s.state.crowd.held(), 100);
    let refused = s.get("2001:db8:5:999::1", PAGE).await;
    assert!(refused.starts_with("HTTP/1.1 503"), "{refused}");
    assert!(refused.contains("retry-after: 2") && refused.contains("nosniff"));
}

#[tokio::test]
async fn a_full_server_still_says_it_is_alive() {
    let s = Shared::new(Crowd::new(6, 2, LONG)).await;
    let mut held = vec![];
    for i in 0..6 {
        held.push(s.half(&format!("192.0.2.{}", i / 2)).await);
    }
    s.until_held(6).await;
    assert!(s.get("192.0.2.9", PAGE).await.starts_with("HTTP/1.1 503"));
    for path in ["/api/health", "/api/ready"] {
        let watcher = s.get("192.0.2.9", path).await;
        assert!(watcher.starts_with("HTTP/1.1 200"), "{path} {watcher}");
    }
    held.clear();
    let again = async { while !s.get("192.0.2.9", PAGE).await.starts_with("HTTP/1.1 200") {} };
    tokio::time::timeout(SOON, again).await.expect("no place");
}

/// Sending a byte now and then doesn't keep a request going.
#[tokio::test]
async fn a_body_that_never_finishes_arriving_is_dropped() {
    let s = Shared::new(Crowd::new(6, 2, SHORT)).await;
    let mut c = s.half("192.0.2.1").await;
    s.until_held(1).await;
    let trickle = async {
        while c.write_all(b" ").await.is_ok() {
            tokio::time::sleep(SHORT / 10).await;
        }
    };
    tokio::time::timeout(SOON, trickle).await.expect("held on");
    assert_eq!(s.state.crowd.held(), 0);
}

/// An answer counts until it is read, or large ones would be free to ask for.
#[tokio::test]
async fn an_unread_answer_holds_its_place() {
    let mut config = Config::for_tests();
    config.trust_proxy = true;
    let mut state = AppState::new(config).unwrap();
    state.crowd = Arc::new(Crowd::new(6, 1, LONG));
    let app = Router::new()
        .route("/big", get(|| async { vec![b'x'; BIG] }))
        .layer(axum::middleware::from_fn_with_state(state.clone(), share));
    let s = Shared {
        s: serve(app, limits()).await,
        state,
    };
    let head =
        "GET /big HTTP/1.1\r\nhost: x\r\nx-forwarded-for: 192.0.2.1\r\nconnection: close\r\n\r\n";
    let mut first = s.s.send(head).await;
    first.read_exact(&mut [0; 9]).await.unwrap();
    let second = rest(s.s.send(head).await).await;
    assert!(second.starts_with(b"HTTP/1.1 503"));
    assert!(rest(first).await.len() > BIG - 9);
    s.until_free().await;
}

impl Shared {
    async fn until_free(&self) {
        let free = async {
            while self.state.crowd.held() > 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(SOON, free).await.expect("still held");
    }
}

/// The real program, on a database of its own. It doesn't outlive the test.
#[cfg(unix)]
struct Program {
    child: std::process::Child,
    dir: std::path::PathBuf,
    at: SocketAddr,
}

#[cfg(unix)]
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The first account.
#[cfg(unix)]
const SETUP: &str = r#"{"code":"test-setup-token-123456","name":"Avery","email":"avery@studio.example","password":"a long enough password"}"#;

#[cfg(unix)]
impl Program {
    /// `files` is how many it may have open.
    async fn start(name: &str, env: &[(&str, &str)], files: usize) -> Self {
        Self::start_with(name, env, files, |_| ()).await
    }

    async fn start_with(
        name: &str,
        env: &[(&str, &str)],
        files: usize,
        change: impl FnOnce(&mut std::process::Command),
    ) -> Self {
        let dir = std::env::temp_dir().join(format!("dash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = port.local_addr().unwrap();
        drop(port);
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", &format!("ulimit -n {files}; exec \"$0\"")])
            .arg(env!("CARGO_BIN_EXE_dashboard-server"))
            .env("DASHBOARD_BIND", at.to_string())
            .env("DASHBOARD_DATABASE", dir.join("t.sqlite3"))
            .env("DASHBOARD_SETUP_TOKEN", "test-setup-token-123456")
            .env("DASHBOARD_COOKIE_SECURE", "false")
            .envs(env.iter().copied())
            .stdout(std::fs::File::create(dir.join("log")).unwrap());
        change(&mut command);
        let child = command.spawn().unwrap();
        let program = Program { child, dir, at };
        drop(program.connect().await);
        program
    }

    async fn connect(&self) -> TcpStream {
        let connect = async {
            loop {
                if let Ok(c) = TcpStream::connect(self.at).await {
                    return c;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(SOON, connect).await.expect("no start")
    }

    /// Begins to send this, and gives what is still to send.
    async fn half(&self, path: &str, body: &'static str) -> (TcpStream, &'static str) {
        let (first, last) = body.split_at(20);
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: x\r\nx-roma-request: 1\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{first}",
            body.len()
        );
        let mut c = self.connect().await;
        c.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(SHORT).await;
        (c, last)
    }

    fn signal(&self, name: &str) {
        let sent = std::process::Command::new("kill")
            .args([name, &self.child.id().to_string()])
            .status();
        assert!(sent.unwrap().success());
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap()
    }

    async fn exit(&mut self) -> std::process::ExitStatus {
        let ended = async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(SOON, ended).await.expect("still runs")
    }
}

/// The history knows of a wrong password given while the server stops.
#[cfg(unix)]
#[tokio::test]
async fn a_wrong_password_during_the_stop_is_on_record() {
    let mut program = Program::start("late", &[], 500).await;
    let (mut c, last) = program.half("/api/setup", SETUP).await;
    c.write_all(last.as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    c.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 200");
    let wrong = r#"{"email":"avery@studio.example","password":"not my password"}"#;
    let (mut c, last) = program.half("/api/auth/login", wrong).await;
    program.signal("-TERM");
    tokio::time::sleep(SHORT).await;
    c.write_all(last.as_bytes()).await.unwrap();
    assert!(rest(c).await.starts_with(b"HTTP/1.1 400"));
    assert!(program.exit().await.success());
    let sql = "SELECT count(*) FROM activity WHERE action = 'access.failed' AND about_id = 1";
    let db = rusqlite::Connection::open(program.dir.join("t.sqlite3")).unwrap();
    let rows: i64 = db.query_row(sql, [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
}

/// What systemd and containers send. A write that is on its way in is
/// answered and kept, and the database is one whole file afterwards.
#[cfg(unix)]
#[tokio::test]
async fn sigterm_keeps_the_write_that_is_running() {
    let mut program = Program::start("sigterm", &[], 500).await;
    let (mut c, last) = program.half("/api/setup", SETUP).await;
    program.signal("-TERM");
    tokio::time::sleep(SHORT).await;
    c.write_all(last.as_bytes()).await.unwrap();
    let answer = rest(c).await;
    assert!(answer.starts_with(b"HTTP/1.1 200"), "{answer:?}");
    assert!(program.exit().await.success());
    let wal = std::fs::metadata(program.dir.join("t.sqlite3-wal")).map_or(0, |m| m.len());
    assert_eq!(wal, 0, "bytes left outside the database file");
    let users: i64 = rusqlite::Connection::open(program.dir.join("t.sqlite3"))
        .and_then(|c| c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(users, 1);
}

/// `dashboard-server 2>&1 | tee log` and Ctrl-C: who reads the log is gone
/// first. The app still stops as always.
#[cfg(unix)]
#[tokio::test]
async fn it_stops_when_nobody_reads_the_log_any_more() {
    use std::process::Stdio;
    let mut program = Program::start_with("unread", &[], 500, |c| {
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
    })
    .await;
    drop((program.child.stdout.take(), program.child.stderr.take()));
    program.signal("-TERM");
    assert!(program.exit().await.success());
}

/// Someone at the keyboard who doesn't want to wait for what still runs.
#[cfg(unix)]
#[tokio::test]
async fn a_second_signal_ends_it_at_once() {
    let mut program = Program::start("twice", &[], 500).await;
    let _held = program.half("/api/setup", SETUP).await;
    program.signal("-INT");
    tokio::time::sleep(SHORT).await;
    assert!(program.child.try_wait().unwrap().is_none(), "didn't wait");
    let asked = std::time::Instant::now();
    program.signal("-INT");
    assert_eq!(program.exit().await.code(), Some(1));
    assert!(asked.elapsed() < Duration::from_secs(5));
}

/// Behind a proxy every connection comes from one place, so connections per
/// network aren't counted; without one they are, and the log says why nobody
/// gets far.
#[cfg(unix)]
#[tokio::test]
async fn connections_per_network_count_only_without_a_proxy() {
    for (trust, expected) in [("true", 120), ("false", 100)] {
        let env = [("DASHBOARD_TRUST_PROXY", trust)];
        let program = Program::start(&format!("proxy-{trust}"), &env, 500).await;
        let mut held = vec![];
        for i in 0..120 {
            let mut c = program.connect().await;
            let head = format!(
                "GET /api/health HTTP/1.1\r\nhost: x\r\nx-forwarded-for: 192.0.2.{i}\r\n\r\n"
            );
            let _ = c.write_all(head.as_bytes()).await;
            if matches!(c.read(&mut [0; 9]).await, Ok(9)) {
                held.push(c);
            }
        }
        assert_eq!(held.len(), expected, "trust {trust}");
        let told = program.log().matches("came with X-Forwarded-For").count();
        assert_eq!(told, usize::from(trust == "false"), "trust {trust}");
    }
}

/// Out of file descriptors, it waits for some to come free and goes on.
#[cfg(unix)]
#[tokio::test]
async fn running_out_of_files_is_not_the_end() {
    let program = Program::start("files", &[], 50).await;
    let mut held = vec![];
    for _ in 0..80 {
        held.push(program.connect().await);
    }
    let failed = async {
        while !program.log().contains("can't accept a connection") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(SOON, failed)
        .await
        .expect("had enough");
    held.clear();
    let mut c = program.connect().await;
    let ask = b"GET /api/health HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
    c.write_all(ask).await.unwrap();
    assert!(rest(c).await.starts_with(b"HTTP/1.1 200"));
}
