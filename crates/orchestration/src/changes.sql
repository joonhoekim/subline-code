-- A task the lead no longer wants. It keeps its number and its history. A client
-- from before this table sees it as unstarted, so the first two
-- triggers refuse a start and a task that would wait for it for ever.
CREATE TABLE cancelled_tasks (
  task INTEGER PRIMARY KEY REFERENCES tasks(id),
  reason TEXT NOT NULL,
  at_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER))
);
CREATE TRIGGER check_cancelled_task BEFORE INSERT ON runs
WHEN EXISTS (SELECT 1 FROM cancelled_tasks WHERE task=NEW.task) BEGIN
  SELECT RAISE(ABORT, 'the task was cancelled');
END;
CREATE TRIGGER check_cancelled_predecessor BEFORE INSERT ON task_dependencies
WHEN EXISTS (SELECT 1 FROM cancelled_tasks WHERE task=NEW.predecessor) BEGIN
  SELECT RAISE(ABORT, 'a prerequisite was cancelled');
END;
CREATE TRIGGER event_cancelled AFTER INSERT ON cancelled_tasks BEGIN
  INSERT INTO task_events(kind,task) VALUES('cancelled',NEW.task);
END;

-- It may still have prerequisites, and nobody can start it when they are done.
CREATE TRIGGER no_ready_when_cancelled AFTER INSERT ON task_events
WHEN NEW.kind='ready' AND EXISTS (SELECT 1 FROM cancelled_tasks WHERE task=NEW.task) BEGIN
  DELETE FROM task_events WHERE seq=NEW.seq;
END;

-- A parent need not wait for a delegated task that was cancelled.
DROP TRIGGER check_worker_children;
CREATE TRIGGER check_worker_children BEFORE UPDATE OF state ON runs
WHEN NEW.state='review' AND EXISTS (
    SELECT 1 FROM delegations d JOIN tasks t ON t.id=d.task
    JOIN runs c ON c.id=t.current_run WHERE d.parent_run=NEW.id AND c.state!='closed'
      AND NOT EXISTS (SELECT 1 FROM cancelled_tasks x WHERE x.task=t.id)
)
BEGIN
    SELECT RAISE(ABORT, 'the lead must accept all delegated tasks before finish');
END;
