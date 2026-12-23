-- Where each account signed in from lately: a browser, by the cookie it
-- keeps, or a network. Wrong passwords from there have a count of their own,
-- so strangers can't lock someone out. `place` is a SHA-256 hash.
CREATE TABLE known_places (
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    place           TEXT NOT NULL,
    expires_at      TEXT NOT NULL,
    PRIMARY KEY (user_id, place)
) WITHOUT ROWID;
