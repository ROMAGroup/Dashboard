-- For tests that name these rows by number: 1 is the first there is, not one from
-- the clock (db::next_by_clock).
CREATE TRIGGER small_comments AFTER INSERT ON comments WHEN new.id > 1000000 BEGIN
    UPDATE comments SET id = (SELECT COUNT(*) FROM comments) WHERE id = new.id;
END;
CREATE TRIGGER small_readings AFTER INSERT ON readings WHEN new.id > 1000000 BEGIN
    UPDATE readings SET id = (SELECT COUNT(*) FROM readings) WHERE id = new.id;
END;
CREATE TRIGGER small_invites AFTER INSERT ON invites WHEN new.id > 1000000 BEGIN
    UPDATE invites SET id = (SELECT COUNT(*) FROM invites) WHERE id = new.id;
END;
CREATE TRIGGER small_projects AFTER INSERT ON projects WHEN new.id > 1000000 BEGIN
    UPDATE projects SET id = (SELECT COUNT(*) FROM projects) WHERE id = new.id;
END;
