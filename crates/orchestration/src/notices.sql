-- What a worker tells without needing an answer. It goes to the lead. Trees in
-- run_notify may send to the user instead.
CREATE TABLE run_notices (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  body TEXT NOT NULL,
  sent_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER)),
  read_ms INTEGER
);
CREATE INDEX unread_notices ON run_notices(run, id) WHERE read_ms IS NULL;
CREATE TABLE run_notify (
  root_run INTEGER PRIMARY KEY REFERENCES runs(id)
);
ALTER TABLE task_events ADD COLUMN notice INTEGER REFERENCES run_notices(id);
CREATE TRIGGER event_notice AFTER INSERT ON run_notices BEGIN
  INSERT INTO task_events(kind,task,run,notice)
  SELECT 'notice',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;
