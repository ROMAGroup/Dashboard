-- A team's history (routes/activity.rs) walks this newest first and
-- stops at the page size, instead of scanning every row (about 10-15 ms
-- at 150,000 rows for a team with little history).
CREATE INDEX activity_team ON activity(team_id, id);
