# Third-party notices

## Vendored agent skill (documentation only, not shipped in the app)
| Path | Upstream | License |
|---|---|---|
| `.claude/skills/impeccable/` | https://github.com/pbakaus/impeccable (Paul Bakaus) | Apache-2.0, see its `LICENSE` and `UPSTREAM-NOTICE.md` |

It is copied in part; its `VENDORED.md` says exactly what.

## Shipped dependencies
The server's crates are listed in `server/Cargo.lock` and the web app's npm
packages in `web/package-lock.json`, each under its own license (MIT,
Apache-2.0, ISC, or OFL-1.1 for the Geist font). Run `cargo about` or
`npx license-checker` for a full report.
