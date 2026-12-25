# Installing the Dashboard on a computer

The Dashboard runs on one ordinary computer (Windows, macOS or Linux) that
stays on and online. Everyone else uses it in their browser from anywhere.
That computer holds all the data, so pick one that is on most of the time.

## 1. Get the app
Download the zip for your system from the repo's **Releases** page
(`roma-dashboard-windows-x64.zip`, `-macos-arm64`, or `-linux-x64`) and unzip
it into a folder that will stay put, for example `Documents/ROMA Dashboard`.
The folder holds:
```
dashboard-server(.exe)   the program
web/                     the app people see in their browser
dashboard.env.example    settings template
data/                    created on first start: the database. See Backups.
```
No release yet? Build one from source (needs Rust and Node 20+):
`cd web && npm ci && npm run build`, `cd ../server && cargo build --release`,
then put `server/target/release/dashboard-server` and `web/dist` (renamed to
`web`) in one folder.

On macOS, the first time: `xattr -dr com.apple.quarantine "<folder>"`, because
the program isn't signed by Apple.

## 2. Settings
Copy `dashboard.env.example` to `dashboard.env` in the same folder and edit it.
You need at least:
```
DASHBOARD_PUBLIC_ORIGIN=https://<the address from step 3>
DASHBOARD_TRUST_PROXY=true
DASHBOARD_SECRET_KEY=<output of: dashboard-server gen-key>
```
Keep `DASHBOARD_BIND=127.0.0.1:8080` so only the tunnel on this computer can
reach the app directly. `DASHBOARD_TRUST_PROXY=true` is right only because of
that: it believes the visitor's address the tunnel passes on, which the limits
on wrong passwords count by. `dashboard.env` holds secrets: never share it or put it
in the repo.

## 3. Put it on the internet, with HTTPS
Don't open ports on your router. Use a tunnel, which gives the app a public
HTTPS address and forwards it to this computer.

**Tailscale Funnel** (free, no domain needed):
1. Install Tailscale on the computer and sign in.
2. In the Tailscale admin console, enable HTTPS certificates and Funnel.
3. Run `tailscale funnel --bg 8080`. It prints your address, like
   `https://roma-pc.tail1234.ts.net`. Use that as `DASHBOARD_PUBLIC_ORIGIN`.

**Cloudflare Tunnel** (free, if the studio owns a domain on Cloudflare):
create a tunnel in Cloudflare Zero Trust, point a hostname such as
`dashboard.<your domain>` at `http://localhost:8080`, and run `cloudflared` as
a service. Use that hostname as `DASHBOARD_PUBLIC_ORIGIN`.

## 4. Start it
Run `dashboard-server` (double-click on Windows, or from a terminal in the
folder). The first time, the window prints a one-time **setup code**. Open your
public address, enter the code, and create the first admin account. Then invite
everyone from **Settings > People**.

Everyone can then open that address on any device, and install it as an app
on their phone or computer (Help > More you can do > Install it as an app).
Installing needs HTTPS, which the tunnel provides.

## 5. Keep it running
- **Windows**: Task Scheduler > Create Task > "At startup", run
  `dashboard-server.exe` with "Start in" set to the folder; tick "Run whether
  user is logged on or not".
- **macOS**: a LaunchAgent, or add it to Login Items and keep the user logged in.
- **Linux**: a systemd service (see [deploy.md](deploy.md)).
Also stop the computer from sleeping.

## Backups
Losing `data/` means losing everything, so make a copy every day and keep some
on another machine or disk:

```
dashboard-server backup <folder or new file>
```

It is safe while the app runs, and reads the copy back before saying it is
done. **Don't copy the `data/` folder while the app runs**: that gave damaged
copies most of the time. Run it from Task Scheduler (Windows), cron or a
systemd timer (Linux) with a folder, and each copy gets a dated name. Nothing
deletes old copies; clear them out yourself. A copy holds everything people
wrote and their password hashes, so keep it as private as `data/`. The settings
in `dashboard.env` are not in it.

Try a copy now and then: `dashboard-server restore --check <copy>` reads all of
it and says what it holds.

To go back to a copy, which is from before whatever you took away since:
1. Turn off the tunnel or proxy, so that nobody else can reach the app: whoever
   was deactivated since the copy could sign in again with their old password.
2. Stop the app. Move the old `data/dashboard.sqlite3` and any `-wal` and
   `-shm` files beside it somewhere safe.
3. Run `dashboard-server restore <copy>`. It signs everyone out and ends all
   invites, reset links, calendar links, badge keys and the tokens that upload
   or read reports. New entries and teams get numbers from 10,000 further on, so
   that a link to something made after the copy doesn't open something else.
   For example, in a terminal in the app's folder:
   `.\dashboard-server restore data\backups\<name of the copy>` on Windows,
   `./dashboard-server restore data/backups/<name of the copy>` elsewhere.
4. The app takes a sign-in only at its own address, so give it one on this
   computer for now. In `dashboard.env`, change these and note what was there:
   ```
   DASHBOARD_PUBLIC_ORIGIN=http://localhost:8080
   DASHBOARD_COOKIE_SECURE=false
   DASHBOARD_TRUST_PROXY=false
   ```
   Start the app and sign in at that address. Everything else is as it was in
   the copy, so put right what changed since: who is deactivated, roles,
   passwords, teams, who may see a project or an entry, and whether Google
   Calendar is connected.
5. Stop the app, put the three settings back and start it. Then turn the tunnel
   or proxy on again, and make new links and tokens where they are needed.

Settings > Data downloads a JSON export to read elsewhere. It can't be restored.

## Updating
Stop the app, move the program and `web/` somewhere safe in case you want them
back, put the new download's in their place (keep `data/` and
`dashboard.env`), and start it again. Database changes apply automatically,
after the app has put a copy of the database in `data/backups/`. An update
that changes nothing in the database makes no copy.

To go back a version, look in `data/backups/` for the copy that update made:
`version-<number>-<date>-<time>.sqlite3`, with the date and time (UTC) of the
first start after the update. The number is the database's, not the app's.
- **No copy from that update?** Then restore nothing: an older copy would lose
  what was written since. Stop the app, put the older program and its `web/`
  back and start it. If it says that the database is a newer version than it
  knows, that update did make a copy: put the newer program back and look for
  the copy where you keep the others.
- **There is one?** The older program can't use the database as it is now, so
  go back to that copy. Everything written since the update is lost, so keep
  the database you move away in step 2. Follow the five steps above, with one
  more in the middle:
  - Do steps 1 to 3 with the newer program, which ends old sign-ins and links.
  - Put the older program and its `web/` back **before you start the app
    again**: the newer one would change the restored database as soon as it
    starts.
  - Go on with step 4.

To go back more than one update, take the copy from the oldest of them that made
one, and put back the program from before all of them. Didn't keep that program?
Get it where you got the others.

## Google Calendar
Optional. See [google-calendar.md](google-calendar.md).
