-- Software health: projects (repositories), the CI reports they receive, and
-- what the health engine derives from them.
--
-- Reports are immutable. A run is identified by (project, idem_key); sending the
-- same report again changes nothing, and a different report under the same key
-- is refused. Status is computed from these rows on read, so an old report
-- arriving late can never overwrite the status of a newer commit.

-- Visibility: 'public' (anyone, including badges and /v1 without sign-in),
-- 'studio' (every signed-in person) or 'team' (members of team_id).
CREATE TABLE projects (
    id              INTEGER PRIMARY KEY,
    slug            TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    -- GitHub "owner/name". Verified reports must come from this repository.
    repo            TEXT NOT NULL DEFAULT '',
    -- GitHub's numeric repository id, bound by the first verified report so a
    -- deleted and re-created repository with the same name is not trusted.
    repo_id         TEXT,
    default_branch  TEXT NOT NULL DEFAULT 'main',
    visibility      TEXT NOT NULL CHECK (visibility IN ('public', 'studio', 'team')),
    team_id         INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    policy          TEXT NOT NULL DEFAULT '{}',
    -- Lets private projects show badges in places that can't sign in
    -- (a private README). Grants read access to badge images only.
    badge_key       TEXT,
    archived_at     TEXT,
    created_by      INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX projects_repo ON projects(repo COLLATE NOCASE);

-- 'ingest' tokens let self-hosted runners and other CI systems send reports;
-- 'read' tokens let scripts and agents read a private project's /v1 API.
CREATE TABLE project_tokens (
    id              INTEGER PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    scope           TEXT NOT NULL CHECK (scope IN ('ingest', 'read')),
    token_hash      TEXT NOT NULL UNIQUE,
    created_by      INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at      TEXT NOT NULL,
    last_used_at    TEXT,
    revoked_at      TEXT
);
CREATE INDEX project_tokens_project ON project_tokens(project_id);

CREATE TABLE commits (
    id              INTEGER PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha             TEXT NOT NULL,
    -- Orders commits on a branch: the reported committer date, clamped so it
    -- is never later than when we first heard of the commit.
    order_at        TEXT NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    author          TEXT NOT NULL DEFAULT '',
    first_seen_at   TEXT NOT NULL,
    UNIQUE (project_id, sha)
);

CREATE TABLE runs (
    id              INTEGER PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    commit_id       INTEGER NOT NULL REFERENCES commits(id) ON DELETE CASCADE,
    idem_key        TEXT NOT NULL,
    report_hash     TEXT NOT NULL,
    check_name      TEXT NOT NULL,
    branch          TEXT NOT NULL,
    event           TEXT NOT NULL DEFAULT '',
    provider        TEXT NOT NULL,
    workflow        TEXT NOT NULL DEFAULT '',
    job             TEXT NOT NULL DEFAULT '',
    run_id          TEXT NOT NULL,
    run_attempt     INTEGER NOT NULL,
    run_url         TEXT NOT NULL DEFAULT '',
    runner          TEXT NOT NULL DEFAULT '',
    conclusion      TEXT NOT NULL CHECK (conclusion IN ('success', 'failure', 'cancelled')),
    started_at      TEXT,
    finished_at     TEXT,
    duration_ms     INTEGER,
    tests_total     INTEGER NOT NULL DEFAULT 0,
    tests_passed    INTEGER NOT NULL DEFAULT 0,
    tests_failed    INTEGER NOT NULL DEFAULT 0,
    tests_skipped   INTEGER NOT NULL DEFAULT 0,
    tests_flaky     INTEGER NOT NULL DEFAULT 0,
    coverage_lines  REAL,
    coverage_branches REAL,
    errors          INTEGER NOT NULL DEFAULT 0,
    warnings        INTEGER NOT NULL DEFAULT 0,
    sec_critical    INTEGER,
    sec_high        INTEGER,
    sec_medium      INTEGER,
    sec_low         INTEGER,
    -- 'oidc': GitHub proved repository, commit and run. 'token': a project
    -- token holder sent it; repository identity is not proven.
    auth            TEXT NOT NULL CHECK (auth IN ('oidc', 'token')),
    verified        INTEGER NOT NULL,
    actor           TEXT NOT NULL DEFAULT '',
    received_at     TEXT NOT NULL,
    -- The sanitized report. Failure excerpts and diagnostic samples are
    -- removed after the retention period; the counts above stay.
    report          TEXT NOT NULL,
    details_purged_at TEXT,
    UNIQUE (project_id, idem_key)
);
CREATE INDEX runs_commit ON runs(commit_id);
CREATE INDEX runs_branch ON runs(project_id, branch);
CREATE INDEX runs_received ON runs(project_id, received_at);

CREATE TABLE run_suites (
    run_id          INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    grp             TEXT NOT NULL DEFAULT '',
    tests           INTEGER NOT NULL,
    passed          INTEGER NOT NULL,
    failed          INTEGER NOT NULL,
    skipped         INTEGER NOT NULL,
    duration_ms     INTEGER,
    PRIMARY KEY (run_id, name)
);
CREATE INDEX run_suites_name ON run_suites(name);

CREATE TABLE run_benchmarks (
    run_id          INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    value           REAL NOT NULL,
    unit            TEXT NOT NULL,
    lower_is_better INTEGER NOT NULL,
    PRIMARY KEY (run_id, name)
);

-- Tests seen failing and then passing (on retry, or across attempts of the
-- same commit). fixed_at is set once a test stays clean for 10 runs.
CREATE TABLE flaky_tests (
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    check_name      TEXT NOT NULL,
    test            TEXT NOT NULL,
    first_seen_at   TEXT NOT NULL,
    last_seen_at    TEXT NOT NULL,
    last_run_id     INTEGER NOT NULL,
    times           INTEGER NOT NULL DEFAULT 1,
    fixed_at        TEXT,
    PRIMARY KEY (project_id, check_name, test)
);

-- The project health timeline. Append-only, like the activity log.
CREATE TABLE health_events (
    id              INTEGER PRIMARY KEY,
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    at              TEXT NOT NULL,
    kind            TEXT NOT NULL,
    branch          TEXT NOT NULL,
    commit_sha      TEXT,
    run_id          INTEGER REFERENCES runs(id) ON DELETE SET NULL,
    title           TEXT NOT NULL,
    detail          TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX health_events_project ON health_events(project_id, at);

-- Last status the engine reported per branch, to detect transitions.
CREATE TABLE branch_state (
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch          TEXT NOT NULL,
    status          TEXT NOT NULL,
    commit_sha      TEXT,
    updated_at      TEXT NOT NULL,
    PRIMARY KEY (project_id, branch)
);

-- GitHub OIDC token ids already used. One token sends one report.
CREATE TABLE oidc_replay (
    jti             TEXT PRIMARY KEY,
    idem_key        TEXT NOT NULL,
    expires_at      TEXT NOT NULL
);
