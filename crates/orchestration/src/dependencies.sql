CREATE TABLE task_dependencies (
  task INTEGER NOT NULL REFERENCES tasks(id),
  predecessor INTEGER NOT NULL REFERENCES tasks(id),
  follow_up INTEGER REFERENCES runs(id),
  PRIMARY KEY(task, predecessor),
  CHECK (predecessor < task)
);
CREATE UNIQUE INDEX one_follow_up_source ON task_dependencies(task) WHERE follow_up IS NOT NULL;
CREATE INDEX dependants ON task_dependencies(predecessor, task);

CREATE VIEW task_dependency_states AS
SELECT d.task, d.predecessor, d.follow_up, coalesce(r.state, 'pending') AS state
FROM task_dependencies d
LEFT JOIN tasks t ON t.id=d.predecessor
LEFT JOIN runs r ON r.id=t.current_run AND r.task=t.id;

CREATE VIEW task_blockers AS
SELECT task, 'blocked by ' || group_concat('T' || predecessor || ' (' || state || ')',
                                          ', ' ORDER BY predecessor) AS message
FROM task_dependency_states WHERE state!='closed' GROUP BY task;

-- Clients launched before the upgrade do not check dependencies before claiming.
CREATE TRIGGER check_task_dependencies BEFORE INSERT ON runs
BEGIN
  SELECT RAISE(ABORT, message) FROM task_blockers WHERE task=NEW.task;
END;
