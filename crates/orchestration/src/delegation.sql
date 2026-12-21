-- A new root attempt gets its own budget. A retry of a child keeps its place.
CREATE TABLE worker_limits (
    root_run INTEGER PRIMARY KEY REFERENCES runs(id),
    max_workers INTEGER NOT NULL CHECK(max_workers >= 1)
);
CREATE TABLE delegations (
    task INTEGER PRIMARY KEY REFERENCES tasks(id),
    parent_run INTEGER NOT NULL REFERENCES runs(id),
    root_run INTEGER NOT NULL REFERENCES runs(id)
);
CREATE INDEX by_parent_run ON delegations(parent_run);
CREATE INDEX by_root_run ON delegations(root_run);

-- Enforce the same lifecycle for supervisors started by earlier clients.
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

-- Retire the entire outstanding subtree even if recursive triggers are off.
-- As with a manual stop, this invalidates credentials without killing a PTY.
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
