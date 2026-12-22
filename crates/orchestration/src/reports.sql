-- What a report says beside its text. A run without a row reported before this
-- table, or has nothing to add.
CREATE TABLE run_reports (
  run INTEGER PRIMARY KEY REFERENCES runs(id),
  failed INTEGER NOT NULL,
  -- The absolute path of a longer report.
  file TEXT
);
CREATE TABLE run_files (
  run INTEGER NOT NULL REFERENCES runs(id),
  -- Relative to the worktree.
  path TEXT NOT NULL,
  PRIMARY KEY(run, path)
);
-- Where a worker is. No event follows, so it wakes nobody.
CREATE TABLE run_progress (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  body TEXT NOT NULL,
  at_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER))
);
CREATE INDEX progress_of_run ON run_progress(run, id);
-- The file in which the worker's agent keeps its conversation, and the command
-- that opens it again. Both outlive the session.
CREATE TABLE run_records (
  run INTEGER PRIMARY KEY REFERENCES runs(id),
  transcript TEXT,
  resume TEXT
);
-- When the usage limit resets at which a run stopped.
ALTER TABLE run_stalls ADD COLUMN resets_ms INTEGER;
DROP TRIGGER event_stall;
CREATE TRIGGER event_stall AFTER INSERT ON run_stalls BEGIN
  INSERT INTO task_events(kind,task,run,stall)
  SELECT CASE NEW.kind WHEN 'limit' THEN 'limit' ELSE 'stall' END,task,NEW.run,NEW.id
  FROM runs WHERE id=NEW.run;
END;
