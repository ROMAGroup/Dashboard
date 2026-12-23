# SourceControl analysis

The Dashboard watches SourceControl at three levels:

- **Product:** SourceControl's own software-health project (its CI checks,
  tests, coverage), plus a roll-up of everything below: how many installs
  are healthy, which versions and operating systems are in use, how many
  run the newest version, and which problems come up most.
- **Instances:** each working copy a developer or agent uses (`sc init` or
  `sc clone`): version, damage (`sc fsck`), journal integrity (`sc audit`),
  secret leaks (`sc leaks`), uncommitted files, a merge left open, commits
  ahead of and behind the remote, locks, store size and disk space.
- **Servers:** each machine that hosts the repositories clones push to: the
  same checks for every hosted repository, plus disk space. Request counts,
  error rates, clients, TLS expiry and backups have fields ready but stay
  empty until SourceControl has a network server; today a "server" is the
  shared directory clones use as their remote.

```
sc working copy ──dashboard-report sc instance──┐
                                                 ├─> POST /v1/sourcecontrol (project ingest token)
sc host's root ───dashboard-report sc server ────┘     ├─ token's project == snapshot's project, not archived
                                                       ├─ validate + clean, generated_at within 24 h
                                                       ├─ store snapshot (newest 100 per install kept)
                                                       └─ judge: ok / stale / warning / problem
web app <── GET /api/projects/{slug}/sourcecontrol (signed in), or /v1/... with a read token
```

## Set up
1. Add SourceControl as a software-health project (Software health > Add
   project; slug `sourcecontrol`, repository `ROMAGroup/SourceControl`) and
   make an **ingest** token for it.
2. On each machine, with `sc` installed and `DASHBOARD_TOKEN` set to that
   token, run on a schedule (cron, Task Scheduler):
   ```sh
   dashboard-report sc instance --repo <working copy> --server <dashboard address>
   dashboard-report sc server --root <directory of hosted repos> --id <host name> --server <dashboard address>
   ```
   `--person` (or `SC_PERSON`) names who is responsible (hidden from
   signed-out readers); `--name` sets a readable name, shown to anyone who
   can read the project; `--dry-run` prints exactly what would be sent.

## What is sent, and what never is
- Counts and check results only: branches, commits, objects, bytes, files
  changed, leaks and locks counted, check passed or failed, the newest
  commit's time, `sc --version`, the OS family, disk total and free.
- Never paths, file names, commit messages, file contents, the remote's
  address or who made a commit. An instance's id is the random repository id
  in `.sc/config.json`; a server's is the name you pass with `--id`. A
  server's hosted repositories are sent by directory name.
- An install's id shows in the page address to everyone who can see the
  project, signed-out readers of a public one too, who never see the
  person. So an id never carries a person's name: pick a server's `--id`
  by what it does, not who runs it. The demo data follows this, and a test
  checks it.
- Fixed schema (`roma.sc-snapshot/1`), unknown fields refused, text cleaned
  and cut short (`health-report`'s `sc` module), 256 KB at most.

## Rules
Constants in `server/src/sourcecontrol/engine.rs`; the API returns them under
`rules`.

| Finding | Level |
|---|---|
| `sc fsck` found damage, the journal fails `sc audit`, or `sc leaks` finds secrets | problem |
| A merge is left open | warning |
| Disk under 5 % free | problem; under 15 %: warning |
| TLS certificate expired | problem; within 14 days: warning |
| No backup in 48 hours | warning |
| Errors over 20 % of at least 100 requests | problem; over 5 %: warning |
| Older than the newest version any install reported in the last 30 days | warning |
| No snapshot for 7 days (instance) or 24 hours (server) | stale |

Ahead and behind are counted up to the newest commit both histories share.
They are shown, not judged: being behind is normal between pulls.

## Limits
- At most 1,000 installs per project (a new one past that gets 403), 2,000
  snapshots per project per hour, 600 per address per 10 minutes.
- Disk space is read with `df` and not yet on Windows; the snapshot says so
  under `not_measured`.
- The product's "newest version" is the newest any install reports, not a
  release list: SourceControl has no releases yet.

## API
| Endpoint | Returns |
|---|---|
| `POST /v1/sourcecontrol` | Accept a snapshot (ingest token). 201 with `{level, findings, url}`. |
| `GET /api/projects/{slug}/sourcecontrol` | `{project, ci, product, instances, servers, rules}`, worst first. Also under `/v1` with a read token. |
| `GET /api/projects/{slug}/sourcecontrol/{instance\|server}/{id}` | One install, its findings and history, newest first. |

Who can read follows the project's visibility, as for software health. On a
public project, signed-out readers get every count and finding but not
`person` (it comes back `null`), so the page is no public record of who works
when. Signed-in people and the project's own read tokens see it. `--name` is shown to everyone,
so don't put a person's name in it.
