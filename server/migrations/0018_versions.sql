-- Counts the changes to everything else people edit in a form, as 0014 does for
-- entries, so that saving an old copy of it is noticed.
ALTER TABLE teams ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER teams_version AFTER UPDATE OF name, kind, description, color, followed_tags ON teams BEGIN
    UPDATE teams SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE roles ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER roles_version AFTER UPDATE OF name, description, permissions ON roles BEGIN
    UPDATE roles SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE users ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER users_version AFTER UPDATE OF name, title, role, disabled ON users BEGIN
    UPDATE users SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE info_types ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER info_types_version AFTER UPDATE OF name, description, fields ON info_types BEGIN
    UPDATE info_types SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE positions ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER positions_version AFTER UPDATE OF name, description, seats, permissions, term_days, body_id, archived ON positions BEGIN
    UPDATE positions SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE bodies ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER bodies_version AFTER UPDATE OF name, kind, description, quorum_pct, threshold_pct, window_days, parent_id, reg_threshold_pct, archived ON bodies BEGIN
    UPDATE bodies SET version = version + 1 WHERE rowid = new.rowid;
END;
ALTER TABLE projects ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER projects_version AFTER UPDATE OF name, description, repo, default_branch, visibility, team_id, policy, archived_at ON projects BEGIN
    UPDATE projects SET version = version + 1 WHERE rowid = new.rowid;
END;

-- An entry's time of change never repeats and never goes back, whatever
-- changed it, so that tabs from before there were versions, which send that
-- time, are checked too. Changes in one second get the seconds after it.
CREATE TRIGGER entries_updated_at AFTER UPDATE OF updated_at ON entries WHEN new.updated_at <= old.updated_at BEGIN
    UPDATE entries SET updated_at = COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', old.updated_at, '+1 second'), new.updated_at) WHERE id = new.id;
END;
