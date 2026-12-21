-- SourceControl analysis (docs/sourcecontrol.md): every SourceControl
-- installation (a developer's or agent's working copy, or a server that
-- hosts shared repositories) sends snapshots to the project that stands for
-- SourceControl. Snapshots hold counts and check results only.

-- One row per installation. Its key is the id the installation reports;
-- kind keeps an instance and a server with the same id apart.
CREATE TABLE sc_nodes (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK (kind IN ('instance', 'server')),
    node_key      TEXT NOT NULL,
    first_seen_at TEXT NOT NULL,
    last_seen_at  TEXT NOT NULL,
    UNIQUE (project_id, kind, node_key)
);

-- The newest KEEP snapshots per node, as sanitized JSON.
CREATE TABLE sc_snapshots (
    id          INTEGER PRIMARY KEY,
    node_id     INTEGER NOT NULL REFERENCES sc_nodes(id) ON DELETE CASCADE,
    received_at TEXT NOT NULL,
    token_id    INTEGER REFERENCES project_tokens(id) ON DELETE SET NULL,
    body        TEXT NOT NULL
);
CREATE INDEX sc_snapshots_node ON sc_snapshots(node_id, id);
