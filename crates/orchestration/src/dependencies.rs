use super::{Result, Task};
use anyhow::{Context, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub id: i64,
    pub state: String,
}

pub(super) fn attach(
    tx: &Transaction<'_>,
    task: i64,
    root: &str,
    mut after: BTreeSet<i64>,
    follow_up: Option<i64>,
) -> Result<()> {
    let mut source = None;
    if let Some(run) = follow_up {
        let (id, path, state, current): (i64, String, String, Option<i64>) = tx
            .query_row(
                "SELECT t.id,t.root,r.state,t.current_run FROM runs r JOIN tasks t ON t.id=r.task
                 WHERE r.id=?",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .with_context(|| format!("unknown follow-up run R{run}"))?;
        ensure!(path == root, "R{run} belongs to another worktree");
        ensure!(
            current == Some(run),
            "R{run} is no longer current for T{id}"
        );
        ensure!(
            state == "closed",
            "R{run} is {state}, expected a closed run"
        );
        source = Some(id);
        after.insert(id);
    }
    for id in after {
        ensure!(
            super::changes::cancelled(tx, id)?.is_none(),
            "T{id} was cancelled, so nothing can wait for it"
        );
        let run = if source == Some(id) { follow_up } else { None };
        let n = tx.execute(
            "INSERT INTO task_dependencies(task,predecessor,follow_up)
             SELECT ?1,id,?3 FROM tasks WHERE id=?2 AND id<?1",
            params![task, id, run],
        )?;
        ensure!(n == 1, "expected an existing earlier task, got T{id}");
    }
    Ok(())
}

pub(super) fn check(tx: &Transaction<'_>, task: i64) -> Result<()> {
    if let Some(message) = tx
        .query_row(
            "SELECT message FROM task_blockers WHERE task=?",
            [task],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        bail!("T{task} is {message}");
    }
    Ok(())
}

pub(super) fn load(db: &Connection, task: &mut Task) -> Result<()> {
    // A read-only workbench can open a database before the first upgraded writer.
    if !db.table_exists(None, "task_dependencies")? {
        return Ok(());
    }
    let mut stmt = db.prepare_cached(
        "SELECT predecessor,state,follow_up FROM task_dependency_states
         WHERE task=? ORDER BY predecessor",
    )?;
    let mut rows = stmt.query([task.id])?;
    while let Some(row) = rows.next()? {
        task.dependencies.push(Dependency {
            id: row.get(0)?,
            state: row.get(1)?,
        });
        if let Some(run) = row.get(2)? {
            task.follow_up = Some(run);
        }
    }
    Ok(())
}
