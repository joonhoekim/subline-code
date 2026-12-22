-- Who leads each tree of runs, and which process a run's session started.
-- A session number alone can be reused. The process identity cannot.
CREATE TABLE leads (
  id INTEGER PRIMARY KEY,
  daemon BLOB NOT NULL,
  session INTEGER NOT NULL,
  process TEXT NOT NULL,
  UNIQUE(daemon, session, process)
);
CREATE TABLE run_leads (
  root_run INTEGER PRIMARY KEY REFERENCES runs(id),
  lead INTEGER NOT NULL REFERENCES leads(id)
);
CREATE TABLE run_processes (
  run INTEGER PRIMARY KEY REFERENCES runs(id),
  daemon BLOB NOT NULL,
  process TEXT NOT NULL,
  program TEXT NOT NULL
);
CREATE VIEW run_roots AS
SELECT r.id AS run, coalesce(d.root_run, r.id) AS root
FROM runs r LEFT JOIN delegations d ON d.task=r.task;
