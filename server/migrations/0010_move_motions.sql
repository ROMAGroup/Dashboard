-- Motions that move a body (issue #44): once a body has voted, which body it
-- sits under changes only by a passed motion. SQLite can't change a CHECK in
-- place, so this rebuilds `motions` with the new kind and its two columns;
-- every row is copied as it is. Foreign keys are off while migrations run,
-- and checked before the change is kept (db.rs).

CREATE TABLE motions_new (
    id              INTEGER PRIMARY KEY,
    body_id         INTEGER NOT NULL REFERENCES bodies(id),
    title           TEXT NOT NULL,
    text            TEXT NOT NULL DEFAULT '',
    kind            TEXT NOT NULL
                    CHECK (kind IN ('general', 'appoint', 'remove', 'adopt', 'amend', 'repeal', 'move')),
    -- What an appoint or remove motion changes.
    position_key    TEXT REFERENCES positions(key),
    user_id         INTEGER REFERENCES users(id),
    term_id         INTEGER REFERENCES position_terms(id),
    proposer_id     INTEGER NOT NULL REFERENCES users(id),
    -- 'studio' (everyone) or 'body' (its members and the proposer).
    visibility      TEXT NOT NULL DEFAULT 'studio' CHECK (visibility IN ('studio', 'body')),
    status          TEXT NOT NULL DEFAULT 'draft'
                    CHECK (status IN ('draft', 'open', 'passed', 'failed', 'withdrawn')),
    created_at      TEXT NOT NULL,
    opened_at       TEXT,
    closes_at       TEXT,
    decided_at      TEXT,
    -- The rule as it was when voting opened, so later changes to the body
    -- don't change votes under way.
    quorum_pct      INTEGER,
    threshold_pct   INTEGER,
    -- JSON array of the member ids who could vote when voting opened.
    electorate      TEXT NOT NULL DEFAULT '[]',
    yes             INTEGER NOT NULL DEFAULT 0,
    no              INTEGER NOT NULL DEFAULT 0,
    abstain         INTEGER NOT NULL DEFAULT 0,
    -- Why it passed or failed, in words.
    outcome         TEXT NOT NULL DEFAULT '',
    -- What an adopt, amend or repeal motion changes. An amendment records the
    -- version it was written against, so it can't overwrite a newer one.
    regulation_id   INTEGER REFERENCES regulations(id),
    reg_title       TEXT,
    reg_text        TEXT,
    reg_base_version INTEGER,
    -- The body a move motion moves, and the body it goes under (NULL: none,
    -- a top body).
    target_body_id  INTEGER REFERENCES bodies(id),
    new_parent_id   INTEGER REFERENCES bodies(id)
);
INSERT INTO motions_new (id, body_id, title, text, kind, position_key, user_id, term_id, proposer_id,
    visibility, status, created_at, opened_at, closes_at, decided_at, quorum_pct, threshold_pct,
    electorate, yes, no, abstain, outcome, regulation_id, reg_title, reg_text, reg_base_version)
SELECT id, body_id, title, text, kind, position_key, user_id, term_id, proposer_id,
    visibility, status, created_at, opened_at, closes_at, decided_at, quorum_pct, threshold_pct,
    electorate, yes, no, abstain, outcome, regulation_id, reg_title, reg_text, reg_base_version
FROM motions;
DROP TABLE motions;
ALTER TABLE motions_new RENAME TO motions;
CREATE INDEX motions_open ON motions(status, closes_at);
CREATE INDEX motions_body ON motions(body_id);
