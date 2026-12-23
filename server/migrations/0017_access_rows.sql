-- Whose account a wrong password was for. They didn't do it, so they are not
-- the row's actor, but their history shows it.
ALTER TABLE activity ADD COLUMN about_id INTEGER REFERENCES users(id) ON DELETE SET NULL;
-- Sign-ins and the like are few among everything people did: without this,
-- looking for them read the whole history.
CREATE INDEX activity_access ON activity(id) WHERE action LIKE 'access.%';
