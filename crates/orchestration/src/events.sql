-- Installed on existing databases too. Only subsequent transitions are recorded.
CREATE TABLE task_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL CHECK(kind IN (
    'create','start','register','ask','reply','delivery','ack','review','accepted','stopped','ready'
  )),
  task INTEGER NOT NULL REFERENCES tasks(id),
  run INTEGER REFERENCES runs(id),
  question INTEGER REFERENCES questions(id)
);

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
