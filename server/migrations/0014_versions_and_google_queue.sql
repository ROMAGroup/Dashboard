-- Counts the changes to an entry. Times are whole seconds, so two saves in
-- one second looked like one: the second went out to nobody.
ALTER TABLE entries ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
-- In the database, so that no way of changing an entry can forget it.
CREATE TRIGGER entries_version AFTER UPDATE OF kind, title, body, date_start, date_end, all_day, status,
    progress, pinned, visibility, team_id, info_type_id, parent_id, data, archived_at ON entries
BEGIN
    UPDATE entries SET version = version + 1 WHERE id = new.id;
END;

-- The version Google has. It replaces google_synced_at, which nothing reads
-- any more.
ALTER TABLE entries ADD COLUMN google_version INTEGER;
UPDATE entries SET google_version = 1 WHERE google_synced_at >= updated_at;

-- What Google didn't take, and when to try again. One that failed too often
-- is parked: it waits for a person, and holds up nothing else.
CREATE TABLE google_failures (
    -- 'entry' with the entry's id, or 'removal' with the event's id.
    kind            TEXT NOT NULL CHECK (kind IN ('entry', 'removal')),
    item            TEXT NOT NULL,
    -- The version that failed. A newer one starts afresh.
    version         INTEGER NOT NULL DEFAULT 0,
    attempts        INTEGER NOT NULL,
    next_try_at     TEXT NOT NULL,
    error           TEXT NOT NULL,
    parked_at       TEXT,
    PRIMARY KEY (kind, item)
) WITHOUT ROWID;

-- The same for the whole connection, when Google can't be reached at all.
ALTER TABLE google_sync ADD COLUMN failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE google_sync ADD COLUMN next_try_at TEXT;
-- SQLite uses a deleted entry's id again.
CREATE TRIGGER entries_google_failure AFTER DELETE ON entries BEGIN
    DELETE FROM google_failures WHERE kind = 'entry' AND item = CAST(old.id AS TEXT);
END;
