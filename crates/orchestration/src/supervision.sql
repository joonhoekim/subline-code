-- Who leads each tree of runs, and which process a run's session started.
-- A session number alone can be reused. The process identity cannot.
CREATE TABLE leads (
  id INTEGER PRIMARY KEY,
  daemon BLOB NOT NULL,
  session INTEGER NOT NULL,
  process TEXT NOT NULL,
  -- The agent to wake in that session. NULL while waking is off.
  wake_program TEXT,
  -- Events up to here were covered by a line typed into the session.
  woken_seq INTEGER NOT NULL DEFAULT 0,
  woken_ms INTEGER,
  -- Why the last try typed nothing, or why waking went off.
  wake_note TEXT,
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

-- A run that makes no progress. One row for each time it stops, open until work
-- goes on. The screen holds its last lines, which are the program's own words.
CREATE TABLE run_stalls (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  kind TEXT NOT NULL,
  reason TEXT NOT NULL,
  screen TEXT NOT NULL,
  raised_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER)),
  cleared_ms INTEGER
);
CREATE UNIQUE INDEX one_open_stall ON run_stalls(run) WHERE cleared_ms IS NULL;

-- What a lead tells a running worker. A line typed into the session only points
-- here, and typed_ms keeps it from being typed twice.
CREATE TABLE run_messages (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  body TEXT NOT NULL,
  sent_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER)),
  typed_ms INTEGER,
  read_ms INTEGER,
  overdue INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX messages_of_run ON run_messages(run, id);
