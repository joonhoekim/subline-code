-- What several tasks are for. A task has one objective at most.
CREATE TABLE objectives (
  id INTEGER PRIMARY KEY,
  title TEXT NOT NULL,
  created_ms INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec')*1000 AS INTEGER))
);
CREATE TABLE task_objectives (
  task INTEGER PRIMARY KEY REFERENCES tasks(id),
  objective INTEGER NOT NULL REFERENCES objectives(id)
);
CREATE INDEX tasks_of_objective ON task_objectives(objective, task);

-- Also for workers and leads that run a client from before objectives.
CREATE TRIGGER objective_of_delegated AFTER INSERT ON delegations BEGIN
  INSERT OR IGNORE INTO task_objectives(task,objective)
  SELECT NEW.task,o.objective FROM runs r JOIN task_objectives o ON o.task=r.task
  WHERE r.id=NEW.parent_run;
END;
CREATE TRIGGER objective_of_follow_up AFTER INSERT ON task_dependencies
WHEN NEW.follow_up IS NOT NULL BEGIN
  INSERT OR IGNORE INTO task_objectives(task,objective)
  SELECT NEW.task,objective FROM task_objectives WHERE task=NEW.predecessor;
END;
