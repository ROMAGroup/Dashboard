-- Agent scoreboard snapshots sent by AgentEvals (docs/agent-scoreboard.md).
-- Each row is one validated scoreboard; only the newest KEEP rows are kept.
CREATE TABLE agent_score_snapshots (
    id           INTEGER PRIMARY KEY,
    received_at  TEXT NOT NULL,
    generated_at TEXT NOT NULL,
    source_repo  TEXT NOT NULL,
    run_id       TEXT NOT NULL,
    -- GitHub OIDC token id: one token, one upload.
    jti          TEXT NOT NULL UNIQUE,
    body         TEXT NOT NULL
);
