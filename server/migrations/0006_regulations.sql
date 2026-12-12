-- Regulations (About org-model.md): the studio's own numbered rules. Text
-- never changes in place: a passed adopt, amend or repeal motion adds a
-- version or marks the rule repealed, in the same transaction as the result.

CREATE TABLE regulations (
    id              INTEGER PRIMARY KEY,
    -- Shown as R-<number>. Numbers are never reused.
    number          INTEGER NOT NULL UNIQUE,
    title           TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'in_force' CHECK (status IN ('in_force', 'repealed')),
    adopted_at      TEXT NOT NULL,
    repealed_at     TEXT,
    repealed_by     INTEGER REFERENCES motions(id)
);

CREATE TABLE regulation_versions (
    id              INTEGER PRIMARY KEY,
    regulation_id   INTEGER NOT NULL REFERENCES regulations(id),
    version         INTEGER NOT NULL,
    title           TEXT NOT NULL,
    -- Markdown.
    text            TEXT NOT NULL,
    motion_id       INTEGER NOT NULL REFERENCES motions(id),
    effective_at    TEXT NOT NULL,
    UNIQUE (regulation_id, version)
);

-- What an adopt, amend or repeal motion changes. An amendment records the
-- version it was written against, so it can't overwrite a newer one.
ALTER TABLE motions ADD COLUMN regulation_id INTEGER REFERENCES regulations(id);
ALTER TABLE motions ADD COLUMN reg_title TEXT;
ALTER TABLE motions ADD COLUMN reg_text TEXT;
ALTER TABLE motions ADD COLUMN reg_base_version INTEGER;
