-- One row that /api/ready writes, to know that writing works.
CREATE TABLE probe (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    at              TEXT NOT NULL
);
