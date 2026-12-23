-- How much each project's reports added a day, for the daily limit.
CREATE TABLE report_usage (
    project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    day             TEXT NOT NULL,
    bytes           INTEGER NOT NULL,
    PRIMARY KEY (project_id, day)
) WITHOUT ROWID;
