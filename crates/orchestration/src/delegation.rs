//! A worker can create work in its own checkout. The lead retains all decisions.
use super::{Assignment, Claim, Store, Worker, random_key, required};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;

/// Temporary resource budget per root, including the initial worker.
/// Revisit as resource costs change. The model chooses the tree shape.
pub const DEFAULT_MAX_WORKERS: u32 = 20;

#[derive(Debug)]
pub struct Child {
    pub task: i64,
    pub run: i64,
    pub goal: String,
    pub state: String,
    pub result: Option<String>,
    pub evidence: Option<String>,
}

fn budget(db: &Connection, run: i64) -> rusqlite::Result<(i64, u32)> {
    db.query_row(
        "WITH tree(root) AS (SELECT coalesce((SELECT d.root_run FROM delegations d
            JOIN runs r ON r.task=d.task WHERE r.id=?1), ?1))
         SELECT root, max(0,coalesce(l.max_workers,?2)-1-
            (SELECT count(*) FROM delegations WHERE root_run=root))
         FROM tree LEFT JOIN worker_limits l ON l.root_run=root",
        params![run, DEFAULT_MAX_WORKERS],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

impl Store {
    /// Allocate the task, parent link, first attempt and request receipt atomically.
    pub fn delegate(
        &mut self,
        parent: &Worker<'_>,
        a: Assignment<'_>,
        command: &[String],
        key: &str,
    ) -> Result<(i64, Claim)> {
        let Assignment {
            root,
            goal,
            owner,
            files,
            expected,
        } = a;
        for value in [goal, owner, files, expected] {
            required(value)?;
        }
        ensure!(!command.is_empty(), "missing worker command");
        let ticket = random_key()?;
        let payload = json!(["delegate", root, goal, owner, files, expected, command]);
        let (id, fresh) = self.write(Some(parent), key, payload, |tx| {
            parent.active(tx)?;
            let (root_run, remaining) = budget(tx, parent.run)?;
            ensure!(remaining > 0, "worker limit reached for R{root_run}");
            let n = tx.execute(
                "INSERT INTO tasks(root,goal,owner,files,expected)
                 SELECT root,?1,?2,?3,?4 FROM tasks WHERE current_run=?5 AND root=?6",
                params![goal, owner, files, expected, parent.run, root.to_str()],
            )?;
            ensure!(n == 1, "delegation must stay in the assigned worktree");
            let task = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO delegations(task,parent_run,root_run) VALUES(?,?,?)",
                params![task, parent.run, root_run],
            )?;
            Self::start_run(tx, task, &ticket)
        })?;
        let task = self
            .0
            .query_row("SELECT task FROM runs WHERE id=?", [id], |r| r.get(0))?;
        Ok((task, self.launch_claim(task, id, ticket, fresh)?))
    }

    /// Expose only direct assignments and results already accepted by the lead.
    pub fn children(&self, parent: &Worker<'_>) -> Result<(u32, Vec<Child>)> {
        let tx = self.0.unchecked_transaction()?;
        parent.check(&tx)?;
        let (_, remaining) = budget(&tx, parent.run)?;
        let children = tx
            .prepare_cached(
                "SELECT t.id,r.id,t.goal,
                    CASE WHEN EXISTS(SELECT 1 FROM cancelled_tasks WHERE task=t.id)
                         THEN 'cancelled' ELSE r.state END,
                    CASE WHEN r.state='closed' THEN r.result END,
                    CASE WHEN r.state='closed' THEN r.evidence END
             FROM delegations d JOIN tasks t ON t.id=d.task JOIN runs r ON r.id=t.current_run
             WHERE d.parent_run=? ORDER BY t.id",
            )?
            .query_map([parent.run], |r| {
                Ok(Child {
                    task: r.get(0)?,
                    run: r.get(1)?,
                    goal: r.get(2)?,
                    state: r.get(3)?,
                    result: r.get(4)?,
                    evidence: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok((remaining, children))
    }
}
