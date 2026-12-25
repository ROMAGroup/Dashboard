# Deploying on a Linux server

The normal setup is one studio computer with a tunnel: see
[install.md](install.md). This page is the alternative for a Linux server or
VPS with its own domain. The server is one binary plus the built web folder
and a SQLite file.

## Build
```sh
cd web && npm ci && npm run build          # -> web/dist
cd ../server && cargo build --release       # -> server/target/release/dashboard-server
```
Copy `dashboard-server` and `web/dist/` to the machine, e.g.
`/opt/roma-dashboard/{dashboard-server,web}`.

## Configure
Create `/etc/roma-dashboard.env` (mode 600, owned by the service user) from
`.env.example`. At minimum set `DASHBOARD_DATABASE`, `DASHBOARD_WEB_DIR` and
`DASHBOARD_PUBLIC_ORIGIN`.

## Run with systemd
```ini
# /etc/systemd/system/roma-dashboard.service
[Unit]
Description=ROMA Dashboard
After=network.target

[Service]
User=roma-dashboard
EnvironmentFile=/etc/roma-dashboard.env
ExecStart=/opt/roma-dashboard/dashboard-server serve
Restart=on-failure
# SIGTERM finishes running requests and closes the database, in under 35 s.
TimeoutStopSec=45
# Connections and the database's files. The app itself stops at 512 connections.
LimitNOFILE=4096
# New files are the service user's alone.
UMask=0077
StateDirectory=roma-dashboard
StateDirectoryMode=0700
NoNewPrivileges=true
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectKernelLogs=true
ProtectControlGroups=true
ProtectClock=true
ProtectHostname=true
ProtectProc=invisible
RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX
RestrictNamespaces=true
RestrictRealtime=true
RestrictSUIDSGID=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources

[Install]
WantedBy=multi-user.target
```

`StateDirectory` makes `/var/lib/roma-dashboard`, the one folder the service
can write to. `systemd-analyze security roma-dashboard` scores the unit.

## HTTPS
Put a reverse proxy in front. Caddy gets certificates automatically:
```
dashboard.example.com {
    reverse_proxy 127.0.0.1:8080
}
```
Then set `DASHBOARD_TRUST_PROXY=true` (Caddy sets `X-Forwarded-For`), and keep
the app on `127.0.0.1`: someone who reaches it past the proxy could make up
their address and escape the limits.

## First run
Start the service and read the log (`journalctl -u roma-dashboard`). It prints a
one-time setup code. Open the site, enter the code, and create the first admin.
Or create one from the shell:
```sh
sudo -u roma-dashboard env DASHBOARD_CONFIG=/etc/roma-dashboard.env \
  ADMIN_EMAIL=you@example.com ADMIN_NAME="Your Name" \
  /opt/roma-dashboard/dashboard-server create-admin   # reads the password from stdin
```
A program you run by hand reads the service's settings only when
`DASHBOARD_CONFIG` names them. Without that it uses another database.
Then invite everyone from Settings > People.

## Watching it
- `/api/health` answers as long as the program runs. Restart it when this stops.
- `/api/ready` really reads and writes the database, at most every five
  seconds, and answers 503 when that fails or takes over three seconds. Send
  an alert on it; a restart rarely helps (a full disk, say).
- Settings > Server counts refusals, errors and database waits since the start.

## Backups
`dashboard-server backup <folder>` as the service user, on a schedule, and
keep copies off the machine. It is safe while the service runs; copying the
files is not. For example, daily with systemd, after making the folder:
```sh
sudo install -d -o roma-dashboard -m 700 /var/backups/roma-dashboard
```

```ini
# /etc/systemd/system/roma-dashboard-backup.service
[Service]
Type=oneshot
User=roma-dashboard
UMask=0077
EnvironmentFile=/etc/roma-dashboard.env
ExecStart=/opt/roma-dashboard/dashboard-server backup /var/backups/roma-dashboard

# /etc/systemd/system/roma-dashboard-backup.timer
[Timer]
OnCalendar=daily
Persistent=true
[Install]
WantedBy=timers.target
```
Turn it on, make the first copy now and look at it:
```sh
sudo systemctl enable --now roma-dashboard-backup.timer
sudo systemctl start roma-dashboard-backup.service
sudo ls -l /var/backups/roma-dashboard
```

Checking and restoring a copy: [install.md](install.md#backups). Here, stop the
service and restore with its settings:
```sh
sudo -u roma-dashboard env DASHBOARD_CONFIG=/etc/roma-dashboard.env \
  /opt/roma-dashboard/dashboard-server restore <copy>
```
Its first line must name the database in `DASHBOARD_DATABASE`. Where that guide
says `dashboard.env` or `data/`, use `/etc/roma-dashboard.env` and the folder of
`DASHBOARD_DATABASE`. For its step 4, run
`ssh -L 8080:127.0.0.1:8080 <server>` on your own computer and leave it open:
`http://localhost:8080` in your browser is then the server's Dashboard.

## Upgrading
Replace the binary and `web/`, restart. Migrations run on start, after a copy
of the database goes to `backups/` beside it. If that copy can't be made, the
service doesn't start and nothing is changed.

To go back a version, keep the old binary and `web/`, and follow
[install.md](install.md#updating) with the command above.
