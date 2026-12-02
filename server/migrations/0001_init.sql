-- ROMA Dashboard schema, version 1.
-- Timestamps are RFC 3339 UTC text. Entry dates are either YYYY-MM-DD (all-day)
-- or RFC 3339 UTC.

-- Roles decide what someone may do. Three are built in; admins can add more.
-- permissions is a JSON array of permission keys (see auth::PERMISSIONS).
-- The built-in admin role always has every permission, whatever is stored.
CREATE TABLE roles (
    key             TEXT PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description     TEXT NOT NULL DEFAULT '',
    permissions     TEXT NOT NULL DEFAULT '[]',
    builtin         INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL
);
INSERT INTO roles (key, name, description, permissions, builtin, created_at) VALUES
    ('admin', 'Admin', 'Everything, including people, roles, teams and settings.', '[]', 1, '2026-01-01T00:00:00Z'),
    ('member', 'Member', 'Adds and edits anything they can see.',
     '["entries.create","entries.edit","entries.archive","comments.add","readings.log"]', 1, '2026-01-01T00:00:00Z'),
    ('viewer', 'Viewer', 'Reads only.', '[]', 1, '2026-01-01T00:00:00Z');

CREATE TABLE users (
    id              INTEGER PRIMARY KEY,
    email           TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    role            TEXT NOT NULL REFERENCES roles(key),
    password_hash   TEXT NOT NULL,
    disabled        INTEGER NOT NULL DEFAULT 0,
    title           TEXT NOT NULL DEFAULT '',
    calendar_token_hash TEXT UNIQUE,
    created_at      TEXT NOT NULL,
    last_login_at   TEXT
);

CREATE TABLE sessions (
    token_hash      TEXT PRIMARY KEY,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at      TEXT NOT NULL,
    expires_at      TEXT NOT NULL,
    last_seen_at    TEXT NOT NULL,
    user_agent      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE invites (
    id              INTEGER PRIMARY KEY,
    token_hash      TEXT NOT NULL UNIQUE,
    email           TEXT,
    role            TEXT NOT NULL REFERENCES roles(key) ON DELETE CASCADE,
    created_by      INTEGER NOT NULL REFERENCES users(id),
    created_at      TEXT NOT NULL,
    expires_at      TEXT NOT NULL,
    used_at         TEXT,
    used_by         INTEGER REFERENCES users(id),
    -- Set when the link resets an existing account's password instead of
    -- creating a new account.
    reset_user_id   INTEGER REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE teams (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    kind            TEXT NOT NULL CHECK (kind IN ('team', 'role', 'project')),
    description     TEXT NOT NULL DEFAULT '',
    color           TEXT NOT NULL DEFAULT 'ember',
    followed_tags   TEXT NOT NULL DEFAULT '[]',
    created_at      TEXT NOT NULL
);

CREATE TABLE team_members (
    team_id         INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role            TEXT NOT NULL CHECK (role IN ('lead', 'member')),
    PRIMARY KEY (team_id, user_id)
);
CREATE INDEX team_members_user ON team_members(user_id);

CREATE TABLE info_types (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    description     TEXT NOT NULL DEFAULT '',
    fields          TEXT NOT NULL DEFAULT '[]',
    created_at      TEXT NOT NULL
);

CREATE TABLE entries (
    id              INTEGER PRIMARY KEY,
    kind            TEXT NOT NULL CHECK (kind IN ('note', 'info', 'meeting', 'event', 'goal', 'monitor', 'milestone')),
    title           TEXT NOT NULL,
    body            TEXT NOT NULL DEFAULT '',
    date_start      TEXT,
    date_end        TEXT,
    all_day         INTEGER NOT NULL DEFAULT 0,
    status          TEXT NOT NULL DEFAULT '',
    progress        INTEGER,
    pinned          INTEGER NOT NULL DEFAULT 0,
    visibility      TEXT NOT NULL CHECK (visibility IN ('studio', 'team')),
    team_id         INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    info_type_id    INTEGER REFERENCES info_types(id) ON DELETE SET NULL,
    parent_id       INTEGER REFERENCES entries(id) ON DELETE SET NULL,
    data            TEXT NOT NULL DEFAULT '{}',
    source          TEXT NOT NULL DEFAULT 'dashboard' CHECK (source IN ('dashboard', 'google')),
    external_id     TEXT UNIQUE,
    google_event_id TEXT,
    google_synced_at TEXT,
    created_by      INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created_at      TEXT NOT NULL,
    updated_by      INTEGER REFERENCES users(id) ON DELETE SET NULL,
    updated_at      TEXT NOT NULL,
    archived_at     TEXT
);
CREATE INDEX entries_kind ON entries(kind);
CREATE INDEX entries_dates ON entries(date_start, date_end);
CREATE INDEX entries_team ON entries(team_id);

CREATE TABLE entry_tags (
    entry_id        INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    tag             TEXT NOT NULL,
    PRIMARY KEY (entry_id, tag)
);
CREATE INDEX entry_tags_tag ON entry_tags(tag);

CREATE TABLE readings (
    id              INTEGER PRIMARY KEY,
    entry_id        INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    value           REAL NOT NULL,
    note            TEXT NOT NULL DEFAULT '',
    at              TEXT NOT NULL,
    created_by      INTEGER REFERENCES users(id) ON DELETE SET NULL
);
CREATE INDEX readings_entry ON readings(entry_id, at);

CREATE TABLE comments (
    id              INTEGER PRIMARY KEY,
    entry_id        INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    user_id         INTEGER REFERENCES users(id) ON DELETE SET NULL,
    body            TEXT NOT NULL,
    created_at      TEXT NOT NULL
);
CREATE INDEX comments_entry ON comments(entry_id);

-- History. Rows are never updated or deleted by the app.
-- visibility/team_id are copied from the entry when the row is written, so a
-- later visibility change does not leak old history. 'admin' rows are
-- account and settings changes only admins see.
CREATE TABLE activity (
    id              INTEGER PRIMARY KEY,
    at              TEXT NOT NULL,
    actor_id        INTEGER REFERENCES users(id) ON DELETE SET NULL,
    action          TEXT NOT NULL,
    entry_id        INTEGER,
    entry_kind      TEXT,
    entry_title     TEXT NOT NULL DEFAULT '',
    visibility      TEXT NOT NULL CHECK (visibility IN ('studio', 'team', 'admin')),
    team_id         INTEGER,
    detail          TEXT NOT NULL DEFAULT ''
);
CREATE INDEX activity_at ON activity(at);
CREATE INDEX activity_entry ON activity(entry_id);

CREATE TABLE oauth_states (
    state_hash      TEXT PRIMARY KEY,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at      TEXT NOT NULL
);

CREATE TABLE google_sync (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    account_email   TEXT NOT NULL DEFAULT '',
    refresh_token   TEXT NOT NULL,
    calendar_id     TEXT NOT NULL DEFAULT 'primary',
    sync_token      TEXT,
    last_sync_at    TEXT,
    last_error      TEXT,
    connected_by    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    connected_at    TEXT NOT NULL
);

-- Full-text search over entries.
CREATE VIRTUAL TABLE entries_fts USING fts5(title, body, content='entries', content_rowid='id');
CREATE TRIGGER entries_ai AFTER INSERT ON entries BEGIN
    INSERT INTO entries_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER entries_ad AFTER DELETE ON entries BEGIN
    INSERT INTO entries_fts(entries_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
END;
CREATE TRIGGER entries_au AFTER UPDATE OF title, body ON entries BEGIN
    INSERT INTO entries_fts(entries_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
    INSERT INTO entries_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;
