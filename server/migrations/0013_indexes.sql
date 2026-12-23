-- Queries that read a whole table to answer with a page of it. Times at a
-- year of studio and CI use (20,000 entries, 300,000 history rows, 132,000
-- runs), without ANALYZE, which the server never runs.

-- The entry list as it opens: 88 ms -> 2 ms.
CREATE INDEX entries_recent ON entries(pinned DESC, updated_at DESC, id DESC) WHERE archived_at IS NULL;
-- What is part of an entry, on opening it and on deleting it: 6 ms -> 0.
CREATE INDEX entries_parent ON entries(parent_id) WHERE parent_id IS NOT NULL;
-- One person's history: 14 ms -> 0 for someone with little of it.
CREATE INDEX activity_actor ON activity(actor_id, id);
-- A branch's newest commits, for every status, badge and project list:
-- 6 ms -> 0.1 ms per project.
CREATE INDEX commits_order ON commits(project_id, order_at DESC, first_seen_at DESC, id DESC);
-- Reports whose details are past their time, every hour: 19 ms -> 0.
CREATE INDEX runs_details ON runs(received_at) WHERE details_purged_at IS NULL;
-- Deleting a project looks here once per report.
CREATE INDEX health_events_run ON health_events(run_id) WHERE run_id IS NOT NULL;
