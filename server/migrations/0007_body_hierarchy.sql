-- Bodies under bodies (About org-model.md, studio lead 2026-12-12). Each
-- body sets its own rule for regulation motions, and a regulation binds the
-- body that made it and every body below it.

ALTER TABLE bodies ADD COLUMN parent_id INTEGER REFERENCES bodies(id);
ALTER TABLE bodies ADD COLUMN reg_threshold_pct INTEGER NOT NULL DEFAULT 67
    CHECK (reg_threshold_pct BETWEEN 50 AND 100);

ALTER TABLE regulations ADD COLUMN body_id INTEGER REFERENCES bodies(id);
-- Regulations adopted before this belong to the body whose motion adopted them.
UPDATE regulations SET body_id = (
    SELECT m.body_id FROM regulation_versions v JOIN motions m ON m.id = v.motion_id
    WHERE v.regulation_id = regulations.id AND v.version = 1
);
