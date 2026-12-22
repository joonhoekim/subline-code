-- Requests of a worker's agent that its hook holds. The daemon has the request
-- itself. The mark tells whether it is still the one the lead has read.
CREATE TABLE run_approvals (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  request INTEGER NOT NULL,
  mark TEXT NOT NULL,
  summary TEXT NOT NULL,
  raised_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER)),
  -- When the lead saw all of it.
  shown_ms INTEGER,
  over_ms INTEGER,
  UNIQUE(run, request, mark)
);
CREATE INDEX open_approvals ON run_approvals(run, id) WHERE over_ms IS NULL;
ALTER TABLE task_events ADD COLUMN approval INTEGER REFERENCES run_approvals(id);
CREATE TRIGGER event_approval AFTER INSERT ON run_approvals BEGIN
  INSERT INTO task_events(kind,task,run,approval)
  SELECT 'approval',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;
