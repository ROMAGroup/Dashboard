-- Positions: named seats a person holds for a term (About org-model.md).
-- A position's permissions add to its holders' role while they hold it.
-- Terms are never deleted or rewritten: a term ends by setting ended_at.

CREATE TABLE positions (
    key             TEXT PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description     TEXT NOT NULL DEFAULT '',
    -- How many people can hold it at once.
    seats           INTEGER NOT NULL DEFAULT 1 CHECK (seats BETWEEN 1 AND 50),
    -- JSON array of permission keys (see auth::PERMISSIONS).
    permissions     TEXT NOT NULL DEFAULT '[]',
    -- Optional term length; a term ends by itself after this many days.
    term_days       INTEGER CHECK (term_days IS NULL OR term_days BETWEEN 1 AND 3650),
    archived        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL
);

CREATE TABLE position_terms (
    id              INTEGER PRIMARY KEY,
    position_key    TEXT NOT NULL REFERENCES positions(key),
    user_id         INTEGER NOT NULL REFERENCES users(id),
    started_at      TEXT NOT NULL,
    -- When the term runs out by itself (from term_days), if it does.
    ends_at         TEXT,
    -- When it actually ended; NULL while held.
    ended_at        TEXT,
    -- 'appointed' (directly) or 'motion' (by a passed motion, later).
    how             TEXT NOT NULL CHECK (how IN ('appointed', 'motion')),
    appointed_by    INTEGER REFERENCES users(id),
    ended_by        INTEGER REFERENCES users(id),
    end_reason      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX position_terms_user ON position_terms(user_id) WHERE ended_at IS NULL;
CREATE INDEX position_terms_position ON position_terms(position_key);

-- The studio lead is the first position. It grants nothing by itself until
-- someone who manages governance gives it permissions.
INSERT INTO positions (key, name, description, seats, permissions, created_at) VALUES
    ('studio-lead', 'Studio lead', 'Leads the studio and has the final say on its direction.', 1,
     '[]', '2026-01-01T00:00:00Z');
