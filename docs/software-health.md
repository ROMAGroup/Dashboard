# Software health

CI jobs send a short, structured report for each check on each commit. The
Dashboard judges every commit against the project's policy and shows whether
each repository is healthy, what failed, which commit broke it, whether the
results are current, and whether it's getting slower. It also serves SVG badges
and a JSON API that agents can read.

```
CI job ──report (JSON, ≤512 KB)──> POST /v1/ingest
          GitHub OIDC token          ├─ verify token / project token
          or project token           ├─ validate + sanitize report
                                     ├─ store run (immutable, idempotent)
                                     └─ re-evaluate branch, write timeline events
web app / agents / badges <── GET /v1/projects/…, /health/{p}.svg
```

## Set up a project
1. **Software health > Add project.** Give it a short name (used in URLs and
   reports; it can't change), the GitHub repository (`owner/name`) and the
   branch to judge.
2. Pick who can see it: everyone in the studio, one team, or **public**
   (anyone, without signing in; only for public repositories).
3. Add the reporting step to CI (below). The first verified report links the
   project to that repository's GitHub id; after that, reports from any other
   repository are refused, even if one is renamed to the same name.
4. Optional: edit the policy in the project's **Settings**.

Managing projects needs the `projects.manage` permission (Admin has it; grant it
to other roles in Settings > Roles).

## GitHub Actions
```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    permissions:
      contents: read
      id-token: write        # lets the job prove which repository it is
    steps:
      - uses: actions/checkout@v4
      - run: cargo test -- -Z unstable-options --format junit > target/junit.xml
      - uses: ROMAGroup/Dashboard/report-action@main
        if: ${{ !cancelled() }}
        with:
          server: https://dashboard.example.com
          project: engine
          outcome: ${{ job.status }}     # required
          junit: target/*.xml
          coverage: target/lcov.info
```
The action builds `dashboard-report` from this repository (cached), asks GitHub
for an OIDC token with the Dashboard's origin as audience, and sends the report.
No secret is stored anywhere. Inputs: `check` (defaults to the job id; set it
per matrix leg), `junit` (globs, one per line; prefix `group=` to put suites in a
group, e.g. `e2e=reports/e2e/*.xml`), `coverage` (lcov, Cobertura XML or a JSON
summary), `bench` (JSON), `sarif` (only counts are sent), `diagnostics`
(compiler or lint output: counts plus a few redacted lines), `duration-ms`,
`dry-run`.

`outcome` is required so a build that broke before tests ran can't look green.

## Other CI and build machines
Build `crates/dashboard-report` (or take it from a release) and create an
**ingest** token in the project's settings. Store it as a CI secret.
```sh
export DASHBOARD_TOKEN=...       # never on the command line; --token is refused
dashboard-report --server https://dashboard.example.com --project engine \
  --check build --outcome success \
  --junit 'target/junit/*.xml' --coverage target/lcov.info
```
It detects commit, branch and run id on GitHub Actions, GitLab CI, Buildkite and
Jenkins, or from `git` locally (`--sha`, `--branch` override). `--dry-run`
prints the report. Token reports are shown as **unverified**: anyone holding the
token can send them. Set `"require_verified": true` in the policy to ignore them.

## How a status is decided
- The project's status is the evaluation of the **newest commit** on its branch.
  "Newest" is by commit time (clamped to when the Dashboard received it), not
  by arrival, so a slow workflow for an older commit never overwrites a newer
  commit's status.
- Per check, the latest attempt of a CI run wins. When several CI runs report
  the same check on one commit (a push and a nightly run, say), the report that
  arrived last wins. A cancelled attempt never replaces a result. A pass on a
  retry, or in another run after a failure, counts as flaky.
- Records are immutable. The same run and attempt sent twice with the same
  content is a no-op; with different content it's refused (409).

| Status | Meaning |
|---|---|
| Passing | Every required check passed. |
| Failing | A required check failed, or is missing after `pending_minutes`. |
| Unstable | Works, but a flaky test, optional failure or soft rule needs a look. |
| Pending | The newest commit is waiting for checks (shows the last finished result). |
| Stale | The newest results are older than `stale_after_hours`. |
| No data | Nothing reported yet. |

"Failing since" walks back through the failing streak to the first failing
commit.

## Policy
JSON in the project's settings. Every field has a default, so `{}` is complete.

| Field | Default | Meaning |
|---|---|---|
| `branch` | project branch | Branch whose newest commit is the status. |
| `pending_minutes` | 60 | How long to wait for checks before a missing one counts. |
| `stale_after_hours` | 720 | Older results make the status Stale. 0 turns it off. |
| `require_verified` | false | Only GitHub-verified (OIDC) reports count. |
| `checks` | `[]` | Expected checks: `{name, required: true, when_missing: "fail" \| "use_previous", min_tests, max_duration_minutes}`. |
| `unlisted_checks` | `"required"` | Checks not listed: `required`, `optional` or `ignore`. |
| `optional_failure` | `"unstable"` | Effect of a failing optional check or group. |
| `flaky` | `"unstable"` | Effect of a flaky test or pass on retry. |
| `groups` | `{}` | Suite groups, e.g. `{"e2e": {"required": false}}`. |
| `coverage` | effect fail | `{check, min_lines, max_drop, effect}`. `max_drop` is in points from the previous commit. |
| `benchmarks` | 10%, 5 commits, unstable | `{max_regression_pct, baseline_commits, effect}`. Baseline is the median of earlier commits. |
| `security` | `max_critical: 0`, fail | `{max_critical, max_high, required, effect}`. |
| `rules` | `[]` | Custom: `{name, check?, metric, op, value, effect}`. Metrics: `tests.total`, `tests.failed`, `tests.skipped`, `tests.flaky`, `coverage.lines`, `coverage.branches`, `duration_minutes`, `errors`, `warnings`. Ops: `<`, `<=`, `>`, `>=`, `==`. |

Effects are `fail`, `unstable` or `ignore`. Use `when_missing: "use_previous"`
for workflows that only run when certain paths change.

## API
JSON, no frontend needed. Public projects need no auth. Other projects take a
**read** token (`Authorization: Bearer rdt_...`) or a signed-in session; a
project you can't see returns 404, the same as one that doesn't exist.

| Endpoint | Returns |
|---|---|
| `POST /v1/ingest` | Accept a report (see `crates/health-report` for the schema). |
| `GET /v1/projects` | Every visible project with its status and 30-day uptime. |
| `GET /v1/projects/{p}/status` | Status, reasons, per-check results, "failing since", freshness. |
| `GET /v1/projects/{p}/checks` | The policy, each check's current result, and every check seen with its run count. |
| `GET /v1/projects/{p}/commits/{sha}` | One commit's evaluation and every run (`?branch=`). |
| `GET /v1/projects/{p}/runs/{id}` | One run: suites, failures, benchmarks with baselines, coverage, security, diagnostics. |
| `GET /v1/projects/{p}/history?days=30` | Commits, timeline events, failing suites, flaky tests, timing and benchmark trends. |

The web app uses the same handlers under `/api/projects/...`.

## Badges
`GET /{health|status|build|tests|coverage}/{project}.svg`

Query parameters change presentation only: `layout=standard|compact|expanded`,
`style=technical|minimal|expressive`, `theme=light|dark`, `label=`. Output is
deterministic (same status and options, same bytes) with an ETag. Private
projects need `?key=` with the project's badge key; anyone with that link sees
the badge (status only), so rotate the key to revoke old links.

## Security model
- **Who can report.** A GitHub OIDC token is checked for signature (GitHub's
  JWKS), issuer, audience (this Dashboard's origin), repository and repository
  id (bound on first verified report), owner (`HEALTH_GITHUB_OWNERS`), and that
  its commit, branch, run id and attempt match the report. Each token is
  accepted once. Project tokens are stored as hashes, scoped to one project and
  revocable.
- **Limitation.** OIDC proves a report came from a workflow in the repository.
  Someone with push access can still edit that workflow to report "passing".
  Protect the default branch and workflow files with branch protection and code
  owners; the Dashboard can't fix that from outside.
- **What is stored.** Only structured summaries: counts, durations, failure
  messages (2,000 characters each), a few diagnostic lines. Never full logs or
  environment variables. ANSI codes are stripped and anything that looks like a
  token, key, password or bearer header is redacted. Unknown fields are refused.
  Full logs stay in CI, linked from each run.
- **Retention.** Suite and failure details are purged after
  `HEALTH_DETAIL_RETENTION_DAYS` (default 90); totals and statuses stay. Whole
  reports are kept for good unless `HEALTH_KEEP_DAYS` is set: then those older
  than that go, except on each project's newest 60 commits.
- **Limits.** 512 KB per report, 500 suites, 200 failures, 600 reports per
  token or repository in 10 minutes and 1,200 per project per hour. Reports
  without a right token count for their network (an IPv4 address or an IPv6
  /64): after 30 refused in 10 minutes each further one gets 429, and a made-up
  token isn't looked up any more. A right one gets through whatever others do
  from the same address. A project's reports may add `HEALTH_DAILY_MB` a day
  (UTC). Reports must be generated within 24 hours. A token is checked before
  its report is read. When GitHub's signing keys can't be fetched the answer is
  503, it counts against nobody, and the next fetch waits 5 seconds, then 10,
  20... up to 5 minutes; the uploader tries again by itself.

## Configuration
| Variable | Default |
|---|---|
| `HEALTH_OIDC_AUDIENCE` | `DASHBOARD_PUBLIC_ORIGIN` |
| `HEALTH_OIDC_ISSUER` | `https://token.actions.githubusercontent.com` |
| `HEALTH_OIDC_JWKS_URL` | issuer + `/.well-known/jwks` |
| `HEALTH_GITHUB_OWNERS` | any owner (comma-separated list to restrict, e.g. `ROMAGroup`) |
| `HEALTH_DETAIL_RETENTION_DAYS` | 90 |
| `HEALTH_DAILY_MB` | 200 per project; 0 is no limit |
| `HEALTH_KEEP_DAYS` | unset: reports are kept for good. 30 or more **deletes** older ones |

Ingest must be reachable from CI runners, so the reverse proxy has to expose
`/v1/ingest` (and the badge paths, for public READMEs) to the internet.
