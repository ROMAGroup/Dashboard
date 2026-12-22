-- Events in Google whose entry is gone for good: the next sync deletes them.
CREATE TABLE google_removals (
    event_id        TEXT PRIMARY KEY
) WITHOUT ROWID;

-- The calendar that the event ids on entries belong to while Google is
-- disconnected, so that connecting it again picks up where it was.
CREATE TABLE google_last (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    account_email   TEXT NOT NULL,
    calendar_id     TEXT NOT NULL
);
