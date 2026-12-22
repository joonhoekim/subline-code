-- A task store of the first format, dumped after thirteen tasks went to every state.
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE tasks (
  id INTEGER PRIMARY KEY,
  root TEXT NOT NULL,
  goal TEXT NOT NULL,
  owner TEXT NOT NULL,
  files TEXT NOT NULL,
  expected TEXT NOT NULL,
  current_run INTEGER REFERENCES runs(id)
);
INSERT INTO tasks VALUES(1,'/project','goal waiting','me','src','checks',NULL);
INSERT INTO tasks VALUES(2,'/project','goal running','me','src','checks',1);
INSERT INTO tasks VALUES(3,'/project','goal asking','me','src','checks',2);
INSERT INTO tasks VALUES(4,'/project','goal answered','me','src','checks',3);
INSERT INTO tasks VALUES(5,'/project','goal review','me','src','checks',4);
INSERT INTO tasks VALUES(6,'/project','goal accepted','me','src','checks',5);
INSERT INTO tasks VALUES(7,'/project','goal stopped','me','src','checks',6);
INSERT INTO tasks VALUES(8,'/project','goal exits','me','src','checks',7);
INSERT INTO tasks VALUES(9,'/project','goal parent','me','src','checks',8);
INSERT INTO tasks VALUES(10,'/project','goal blocked','worker','Only files required by the goal','Changed files and verification results',NULL);
INSERT INTO tasks VALUES(11,'/project','goal follow','worker','Only files required by the goal','Changed files and verification results',NULL);
INSERT INTO tasks VALUES(12,'/project','a part','worker','src','checks',9);
INSERT INTO tasks VALUES(13,'/project','then this','me','src','checks',NULL);
CREATE TABLE runs (
  id INTEGER PRIMARY KEY,
  task INTEGER NOT NULL REFERENCES tasks(id),
  state TEXT NOT NULL CHECK(state IN ('starting','running','review','closed','stopped')),
  ticket TEXT,
  session TEXT,
  member TEXT,
  result TEXT,
  evidence TEXT,
  decision TEXT,
  CHECK ((state='starting') = (ticket IS NOT NULL))
);
INSERT INTO runs VALUES(1,2,'running',NULL,'2','6c5cee7b01976db9523a656778b1be08b94b252deaaff4b9b112cf73b415fca9',NULL,NULL,NULL);
INSERT INTO runs VALUES(2,3,'running',NULL,'3','7dcf8fa77bef25298f17c1c249bed29f2b9c2a44bf3b09724747d89310cd6110',NULL,NULL,NULL);
INSERT INTO runs VALUES(3,4,'running',NULL,'4','d0cd4463a0b1eb97ad214fbfe9cf33197fd11d4902442b08c1a39f6679bf45ef',NULL,NULL,NULL);
INSERT INTO runs VALUES(4,5,'review',NULL,'5','424f0f083c3c612001102f30716a877f23c94406d350a555db9cfd1fd0276624','did it','tests pass',NULL);
INSERT INTO runs VALUES(5,6,'closed',NULL,'6','b092c338d173628ab046fff0bd1accf4ae7e105b742e5e764f48485d57e032d9','did it','tests pass','fine');
INSERT INTO runs VALUES(6,7,'stopped',NULL,'7','7476cec7dba9180d2ac96356d4eba939f25feec54e8a6085d1f36c6f1f4e4fed',NULL,NULL,'not needed');
INSERT INTO runs VALUES(7,8,'stopped',NULL,'8','311776230c4a0d23c36b9a83768d861cec64b2278003ea572ec7e032d73bf96d',NULL,NULL,'Exited without a report (exit status: 4)');
INSERT INTO runs VALUES(8,9,'running',NULL,'9','87c11b371a0b12a218ec3772d245f01b29ab6d726e77057c6949418814cd8c1d',NULL,NULL,NULL);
INSERT INTO runs VALUES(9,12,'running',NULL,'10','f0e48818c5a04bd6002e4df8513ccc1f2a128ba450466b93d218a7709a2f74a3',NULL,NULL,NULL);
CREATE TABLE questions (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  body TEXT NOT NULL,
  answer TEXT,
  delivered INTEGER NOT NULL DEFAULT 0,
  acknowledged INTEGER NOT NULL DEFAULT 0,
  CHECK (delivered <= (answer IS NOT NULL) AND acknowledged <= delivered)
);
INSERT INTO questions VALUES(1,2,'which colour?',NULL,0,0);
INSERT INTO questions VALUES(2,3,'which colour?','blue',0,0);
CREATE TABLE requests (
  actor TEXT NOT NULL,
  key TEXT NOT NULL,
  payload TEXT NOT NULL,
  response INTEGER NOT NULL,
  PRIMARY KEY(actor,key)
);
CREATE TABLE task_dependencies (
  task INTEGER NOT NULL REFERENCES tasks(id),
  predecessor INTEGER NOT NULL REFERENCES tasks(id),
  follow_up INTEGER REFERENCES runs(id),
  PRIMARY KEY(task, predecessor),
  CHECK (predecessor < task)
);
INSERT INTO task_dependencies VALUES(10,1,NULL);
INSERT INTO task_dependencies VALUES(11,6,NULL);
INSERT INTO task_dependencies VALUES(13,6,5);
CREATE TABLE task_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL CHECK(kind IN (
    'create','start','register','ask','reply','delivery','ack','review','accepted','stopped','ready'
  )),
  task INTEGER NOT NULL REFERENCES tasks(id),
  run INTEGER REFERENCES runs(id),
  question INTEGER REFERENCES questions(id)
);
INSERT INTO task_events VALUES(1,'create',1,NULL,NULL);
INSERT INTO task_events VALUES(2,'create',2,NULL,NULL);
INSERT INTO task_events VALUES(3,'create',3,NULL,NULL);
INSERT INTO task_events VALUES(4,'create',4,NULL,NULL);
INSERT INTO task_events VALUES(5,'create',5,NULL,NULL);
INSERT INTO task_events VALUES(6,'create',6,NULL,NULL);
INSERT INTO task_events VALUES(7,'create',7,NULL,NULL);
INSERT INTO task_events VALUES(8,'create',8,NULL,NULL);
INSERT INTO task_events VALUES(9,'create',9,NULL,NULL);
INSERT INTO task_events VALUES(10,'create',10,NULL,NULL);
INSERT INTO task_events VALUES(11,'create',11,NULL,NULL);
INSERT INTO task_events VALUES(12,'start',2,1,NULL);
INSERT INTO task_events VALUES(13,'register',2,1,NULL);
INSERT INTO task_events VALUES(14,'start',3,2,NULL);
INSERT INTO task_events VALUES(15,'register',3,2,NULL);
INSERT INTO task_events VALUES(16,'start',4,3,NULL);
INSERT INTO task_events VALUES(17,'ask',3,2,1);
INSERT INTO task_events VALUES(18,'start',5,4,NULL);
INSERT INTO task_events VALUES(19,'register',5,4,NULL);
INSERT INTO task_events VALUES(20,'start',6,5,NULL);
INSERT INTO task_events VALUES(21,'review',5,4,NULL);
INSERT INTO task_events VALUES(22,'start',7,6,NULL);
INSERT INTO task_events VALUES(23,'register',6,5,NULL);
INSERT INTO task_events VALUES(24,'start',8,7,NULL);
INSERT INTO task_events VALUES(25,'review',6,5,NULL);
INSERT INTO task_events VALUES(26,'start',9,8,NULL);
INSERT INTO task_events VALUES(27,'register',7,6,NULL);
INSERT INTO task_events VALUES(28,'register',8,7,NULL);
INSERT INTO task_events VALUES(29,'register',9,8,NULL);
INSERT INTO task_events VALUES(30,'stopped',8,7,NULL);
INSERT INTO task_events VALUES(31,'create',12,NULL,NULL);
INSERT INTO task_events VALUES(32,'start',12,9,NULL);
INSERT INTO task_events VALUES(33,'register',12,9,NULL);
INSERT INTO task_events VALUES(34,'register',4,3,NULL);
INSERT INTO task_events VALUES(35,'ask',4,3,2);
INSERT INTO task_events VALUES(36,'reply',4,3,2);
INSERT INTO task_events VALUES(37,'accepted',6,5,NULL);
INSERT INTO task_events VALUES(38,'ready',11,NULL,NULL);
INSERT INTO task_events VALUES(39,'stopped',7,6,NULL);
INSERT INTO task_events VALUES(40,'create',13,NULL,NULL);
CREATE TABLE worker_limits (
    root_run INTEGER PRIMARY KEY REFERENCES runs(id),
    max_workers INTEGER NOT NULL CHECK(max_workers >= 1)
);
CREATE TABLE delegations (
    task INTEGER PRIMARY KEY REFERENCES tasks(id),
    parent_run INTEGER NOT NULL REFERENCES runs(id),
    root_run INTEGER NOT NULL REFERENCES runs(id)
);
INSERT INTO delegations VALUES(12,8,8);
CREATE TABLE run_previews (
                run INTEGER PRIMARY KEY REFERENCES runs(id),
                url TEXT NOT NULL
            );
INSERT INTO run_previews VALUES(4,'http://localhost:1/x');
INSERT INTO run_previews VALUES(5,'http://localhost:1/x');
CREATE TABLE run_tabs (
                run INTEGER PRIMARY KEY REFERENCES runs(id),
                url TEXT NOT NULL,
                instance TEXT NOT NULL UNIQUE
            );
CREATE VIEW task_dependency_states AS
SELECT d.task, d.predecessor, d.follow_up, coalesce(r.state, 'pending') AS state
FROM task_dependencies d
LEFT JOIN tasks t ON t.id=d.predecessor
LEFT JOIN runs r ON r.id=t.current_run AND r.task=t.id;
CREATE VIEW task_blockers AS
SELECT task, 'blocked by ' || group_concat('T' || predecessor || ' (' || state || ')',
                                          ', ' ORDER BY predecessor) AS message
FROM task_dependency_states WHERE state!='closed' GROUP BY task;
CREATE TRIGGER check_task_dependencies BEFORE INSERT ON runs
BEGIN
  SELECT RAISE(ABORT, message) FROM task_blockers WHERE task=NEW.task;
END;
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
END
;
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
CREATE TRIGGER check_worker_parent BEFORE INSERT ON runs
WHEN EXISTS (SELECT 1 FROM delegations d JOIN runs p ON p.id=d.parent_run
             WHERE d.task=NEW.task AND p.state!='running')
BEGIN
    SELECT RAISE(ABORT, 'delegating run is no longer active');
END;
CREATE TRIGGER check_worker_children BEFORE UPDATE OF state ON runs
WHEN NEW.state='review' AND EXISTS (
    SELECT 1 FROM delegations d JOIN tasks t ON t.id=d.task
    JOIN runs c ON c.id=t.current_run WHERE d.parent_run=NEW.id AND c.state!='closed'
)
BEGIN
    SELECT RAISE(ABORT, 'the lead must accept all delegated tasks before finish');
END;
CREATE TRIGGER retire_worker_children AFTER UPDATE OF state ON runs
WHEN NEW.state='stopped' AND OLD.state!='stopped'
BEGIN
    UPDATE runs SET state='stopped',ticket=NULL,decision='Ancestor R'||NEW.id||' stopped'
    WHERE state IN ('starting','running','review') AND id IN (
        WITH RECURSIVE tree(run) AS (
            SELECT NEW.id
            UNION ALL
            SELECT t.current_run FROM tree JOIN delegations d ON d.parent_run=tree.run
            JOIN tasks t ON t.id=d.task
        )
        SELECT run FROM tree WHERE run!=NEW.id
    );
END;
CREATE INDEX by_checkout ON tasks(root);
CREATE INDEX attempts ON runs(task,id);
CREATE UNIQUE INDEX one_active ON runs(task) WHERE state IN ('starting','running','review');
CREATE INDEX inbox ON questions(run,id);
CREATE UNIQUE INDEX one_follow_up_source ON task_dependencies(task) WHERE follow_up IS NOT NULL;
CREATE INDEX dependants ON task_dependencies(predecessor, task);
CREATE INDEX by_parent_run ON delegations(parent_run);
CREATE INDEX by_root_run ON delegations(root_run);
COMMIT;
PRAGMA user_version=1;
