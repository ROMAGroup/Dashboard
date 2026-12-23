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
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/roma-dashboard
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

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
ADMIN_EMAIL=you@example.com ADMIN_NAME="Your Name" \
  dashboard-server create-admin   # reads the password from stdin
```
Then invite everyone from Settings > People.

## Backups
SQLite in WAL mode. Back up with `sqlite3 dashboard.sqlite3 ".backup backup.sqlite3"`
(safe while running) on a schedule, and keep copies off the machine.
Settings > Data also downloads a JSON export (no secrets).

## Upgrading
Replace the binary and `web/`, restart. Migrations run on start.
