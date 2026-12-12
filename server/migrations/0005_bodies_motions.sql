-- Bodies, motions and votes (About org-model.md). A body's members are the
-- people holding its positions now: one vote per person. Votes, results and
-- motions are never deleted; a mistake is fixed by another motion.

CREATE TABLE bodies (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    kind            TEXT NOT NULL CHECK (kind IN ('board', 'council', 'committee')),
    description     TEXT NOT NULL DEFAULT '',
    -- Share of members who must vote (yes, no or abstain) for a result.
    quorum_pct      INTEGER NOT NULL DEFAULT 50 CHECK (quorum_pct BETWEEN 1 AND 100),
    -- Share of yes among yes and no votes needed for ordinary motions;
    -- removals and regulations need at least two thirds.
    threshold_pct   INTEGER NOT NULL DEFAULT 50 CHECK (threshold_pct BETWEEN 50 AND 100),
    -- Days a motion stays open by default.
    window_days     INTEGER NOT NULL DEFAULT 7 CHECK (window_days BETWEEN 1 AND 60),
    archived        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL
);

ALTER TABLE positions ADD COLUMN body_id INTEGER REFERENCES bodies(id);

CREATE TABLE motions (
    id              INTEGER PRIMARY KEY,
    body_id         INTEGER NOT NULL REFERENCES bodies(id),
    title           TEXT NOT NULL,
    text            TEXT NOT NULL DEFAULT '',
    kind            TEXT NOT NULL CHECK (kind IN ('general', 'appoint', 'remove', 'adopt', 'amend', 'repeal')),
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
    outcome         TEXT NOT NULL DEFAULT ''
);
CREATE INDEX motions_open ON motions(status, closes_at);
CREATE INDEX motions_body ON motions(body_id);

CREATE TABLE votes (
    motion_id       INTEGER NOT NULL REFERENCES motions(id),
    user_id         INTEGER NOT NULL REFERENCES users(id),
    choice          TEXT NOT NULL CHECK (choice IN ('yes', 'no', 'abstain')),
    at              TEXT NOT NULL,
    PRIMARY KEY (motion_id, user_id)
);
