# Security

This repo is public; the running Dashboard holds private studio information.
The design assumes an attacker can read all of this code.

## Reporting
Found a problem? Use GitHub's private vulnerability reporting on this repo,
or tell the studio lead privately (not in a public issue).

## What protects the app
| Area | How |
|---|---|
| Accounts | No default credentials. The first admin is created with a one-time setup code printed to the server log (or `create-admin` on the command line). Everyone else joins by single-use invite links that expire in 7 days. |
| Passwords | Argon2id, 12-character minimum. Wrong passwords are limited per network and per account, without locking people out of browsers they signed in with (docs/architecture.md); unknown emails cost the same time as wrong passwords. |
| Sessions | 256-bit random tokens, stored only as SHA-256 hashes. Cookie is `HttpOnly`, `SameSite=Strict`, `Secure` with the `__Host-` prefix in production. 14-day sliding expiry; "sign out everywhere"; disabling a user ends their sessions. A second cookie, kept for 180 days, marks a browser that signed in before; it opens nothing. |
| CSRF | Every state-changing API call needs the `X-Roma-Request` header and a matching `Origin`. |
| Access | Roles are sets of permissions (Admin, Member, Viewer built in; admins can add more). Nobody can grant a permission, or change a role or account more powerful than their own. Entries are studio-wide or team-only; one SQL filter enforces it for lists, search, calendar, history and exports. History only shows rows that were and still are visible to you. |
| Rate limits | Behind a trusted proxy the client IP is the last `X-Forwarded-For` entry (the one the proxy added), so clients can't forge it. |
| Browser | Strict CSP (`script-src 'self'`, no inline), `frame-ancestors 'none'`, `nosniff`, `Referrer-Policy: same-origin`, HSTS over HTTPS. Links in user content are limited to http, https and mailto. |
| Secrets at rest | The Google refresh token is encrypted (XChaCha20-Poly1305) with `DASHBOARD_SECRET_KEY`. Data export leaves out password hashes, tokens and Google secrets. |
| Calendar feed | Per-user secret URL, shows only studio-wide items, can be rotated or turned off. |
| CI reports | `/v1/ingest` takes a GitHub Actions OIDC token (signature, issuer, audience, repository and its id, owner, commit, run and attempt all checked; each token used once) or a hashed, revocable per-project token, shown as unverified. Reports are size-limited, schema-strict, sanitized (ANSI stripped, secret-looking strings redacted) and never include full logs or environment. Failed authentication is rate limited per IP. See docs/software-health.md. |
| Public projects | Only projects marked public are readable without signing in (status, API, badges). Private ones answer 404 whether or not they exist; private badges need a rotatable badge key. |
| Repo | No data, config or secrets are committed; `.gitignore` blocks databases and `.env`. Tests and demo data use fake people at `studio.example`. |

## Operator checklist
- Serve over HTTPS through a tunnel or reverse proxy; keep `DASHBOARD_COOKIE_SECURE=true` and `DASHBOARD_BIND=127.0.0.1:8080`.
- Set `DASHBOARD_PUBLIC_ORIGIN` to the exact URL people use.
- Set `DASHBOARD_TRUST_PROXY=true` only if your proxy sets `X-Forwarded-For`.
- Keep `data/` and `dashboard.env` readable only by the account running the
  app, and back `data/` up.
- Losing `DASHBOARD_SECRET_KEY` only means reconnecting Google.
- If CI reports to the Dashboard, expose `/v1/ingest` and the badge paths, set
  `HEALTH_GITHUB_OWNERS`, and protect workflow files with branch protection:
  OIDC proves where a report came from, not that the workflow is honest.
