-- Installed on existing databases too. Only subsequent transitions are recorded.
-- The triggers below write every kind. A list of allowed kinds here would need a
-- new table for each addition.
CREATE TABLE task_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,
  task INTEGER NOT NULL REFERENCES tasks(id),
  run INTEGER REFERENCES runs(id),
  question INTEGER REFERENCES questions(id),
  stall INTEGER REFERENCES run_stalls(id),
  message INTEGER REFERENCES run_messages(id),
  -- Its lead read it, so it needs no waking.
  seen INTEGER NOT NULL DEFAULT 0,
  -- NULL for events recorded before times were kept.
  at_ms INTEGER DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER))
);
CREATE INDEX events_of_run ON task_events(run, seq);

CREATE TRIGGER event_create AFTER INSERT ON tasks BEGIN
  INSERT INTO task_events(kind,task) VALUES('create',NEW.id);
END;

CREATE TRIGGER event_start AFTER INSERT ON runs BEGIN
  INSERT INTO task_events(kind,task,run) VALUES('start',NEW.task,NEW.id);
END;

CREATE TRIGGER event_run_state AFTER UPDATE OF state ON runs
WHEN OLD.state != NEW.state BEGIN
  INSERT INTO task_events(kind,task,run)
  VALUES(CASE NEW.state
    WHEN 'running' THEN 'register'
    WHEN 'review' THEN 'review'
    WHEN 'closed' THEN 'accepted'
    WHEN 'stopped' THEN 'stopped'
  END,NEW.task,NEW.id);

  -- The supervisor of a worker launched before stalls were recorded writes only
  -- this note when its worker ends.
  INSERT INTO run_stalls(run,kind,reason,screen)
  SELECT NEW.id,'ended',NEW.decision,''
  WHERE NEW.state='stopped' AND (NEW.decision GLOB 'Exited without a report (*'
                                 OR NEW.decision GLOB 'Worker setup failed: *');

  -- A worktree-scoped observer may not see the prerequisite's acceptance.
  INSERT INTO task_events(kind,task)
  SELECT 'ready',d.task FROM task_dependencies d
  WHERE NEW.state='closed' AND d.predecessor=NEW.task
    AND NOT EXISTS (SELECT 1 FROM task_dependency_states s
                    WHERE s.task=d.task AND s.state!='closed')
  ORDER BY d.task;
END;

CREATE TRIGGER event_ask AFTER INSERT ON questions BEGIN
  INSERT INTO task_events(kind,task,run,question)
  SELECT 'ask',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_reply AFTER UPDATE OF answer ON questions
WHEN OLD.answer IS NULL AND NEW.answer IS NOT NULL BEGIN
  INSERT INTO task_events(kind,task,run,question)
  SELECT 'reply',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_delivery AFTER UPDATE OF delivered ON questions
WHEN OLD.delivered=0 AND NEW.delivered=1 BEGIN
  INSERT INTO task_events(kind,task,run,question)
  SELECT 'delivery',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_ack AFTER UPDATE OF acknowledged ON questions
WHEN OLD.acknowledged=0 AND NEW.acknowledged=1 BEGIN
  INSERT INTO task_events(kind,task,run,question)
  SELECT 'ack',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_stall AFTER INSERT ON run_stalls BEGIN
  INSERT INTO task_events(kind,task,run,stall)
  SELECT 'stall',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

-- A command of the worker shows that it works. A decision or a new attempt
-- settles whatever the earlier one was stuck on.
CREATE TRIGGER event_ends_stall AFTER INSERT ON task_events
WHEN NEW.kind IN ('start','register','ask','delivery','ack','read','review','accepted','stopped') BEGIN
  UPDATE run_stalls SET cleared_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
  WHERE cleared_ms IS NULL AND run IN (SELECT id FROM runs WHERE task=NEW.task);
END;

CREATE TRIGGER event_tell AFTER INSERT ON run_messages BEGIN
  INSERT INTO task_events(kind,task,run,message)
  SELECT 'tell',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_read AFTER UPDATE OF read_ms ON run_messages
WHEN OLD.read_ms IS NULL AND NEW.read_ms IS NOT NULL BEGIN
  INSERT INTO task_events(kind,task,run,message)
  SELECT 'read',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;

CREATE TRIGGER event_unread AFTER UPDATE OF overdue ON run_messages
WHEN OLD.overdue=0 AND NEW.overdue=1 BEGIN
  INSERT INTO task_events(kind,task,run,message)
  SELECT 'unread',task,NEW.run,NEW.id FROM runs WHERE id=NEW.run;
END;
