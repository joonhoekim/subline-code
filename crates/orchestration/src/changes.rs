//! Changing and cancelling a task before a worker has it.
use super::{Result, Store, dependencies, required, stalls};
use anyhow::{Context, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

/// None leaves a part as it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Change<'a> {
    pub goal: Option<&'a str>,
    pub owner: Option<&'a str>,
    pub files: Option<&'a str>,
    pub expected: Option<&'a str>,
    /// All prerequisites from now on.
    pub after: Option<&'a [i64]>,
    /// Some(None) takes the task out of its objective.
    pub objective: Option<Option<i64>>,
    pub root: Option<&'a Path>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cancelled {
    pub reason: String,
    pub at_ms: i64,
}

pub(super) fn cancelled(db: &Connection, task: i64) -> Result<Option<Cancelled>> {
    // A reader may come before the first writer of this version.
    if !db.table_exists(None, "cancelled_tasks")? {
        return Ok(None);
    }
    Ok(db
        .prepare_cached("SELECT reason,at_ms FROM cancelled_tasks WHERE task=?")?
        .query_row([task], |r| {
            Ok(Cancelled {
                reason: r.get(0)?,
                at_ms: r.get(1)?,
            })
        })
        .optional()?)
}

/// The state of the current run, None before the first one.
fn state(tx: &Transaction<'_>, task: i64) -> Result<Option<(i64, String)>> {
    if cancelled(tx, task)?.is_some() {
        bail!("T{task} was cancelled");
    }
    let run = tx
        .query_row(
            "SELECT r.id,r.state FROM tasks t LEFT JOIN runs r ON r.id=t.current_run WHERE t.id=?",
            [task],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        .with_context(|| format!("unknown task T{task}"))?;
    Ok(run.0.zip(run.1))
}

impl Store {
    /// Change a task that no worker has started.
    pub fn update(&mut self, task: i64, change: Change<'_>, key: &str) -> Result<i64> {
        for text in [change.goal, change.owner, change.files, change.expected] {
            text.map_or(Ok(()), required)?;
        }
        let root = change.root.map(Path::canonicalize).transpose()?;
        let root = root.as_deref().map(super::utf8).transpose()?;
        let payload = json!([
            "update",
            task,
            change.goal,
            change.owner,
            change.files,
            change.expected,
            change.after,
            change.objective.map(|o| json!([o])),
            root
        ]);
        self.write(None, key, payload, |tx| {
            if let Some((run, _)) = state(tx, task)? {
                bail!(
                    "T{task} was started as R{run}. Use tell while it runs, or stop it and say in the reason what changes for the next attempt"
                );
            }
            if let Some(root) = root {
                let follows: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM task_dependencies
                                   WHERE task=? AND follow_up IS NOT NULL)",
                    [task],
                    |r| r.get(0),
                )?;
                ensure!(!follows, "T{task} is a follow-up and stays in its worktree");
                tx.execute("UPDATE tasks SET root=? WHERE id=?", params![root, task])?;
            }
            tx.execute(
                "UPDATE tasks SET goal=coalesce(?2,goal),owner=coalesce(?3,owner),
                    files=coalesce(?4,files),expected=coalesce(?5,expected) WHERE id=?1",
                params![
                    task,
                    change.goal,
                    change.owner,
                    change.files,
                    change.expected
                ],
            )?;
            if let Some(after) = change.after {
                tx.execute(
                    "DELETE FROM task_dependencies WHERE task=? AND follow_up IS NULL",
                    [task],
                )?;
                let mut after = after.iter().copied().collect::<BTreeSet<_>>();
                // The source of a follow-up stays.
                let source: Option<i64> = tx
                    .query_row(
                        "SELECT predecessor FROM task_dependencies WHERE task=?",
                        [task],
                        |r| r.get(0),
                    )
                    .optional()?;
                after.retain(|id| Some(*id) != source);
                dependencies::attach(tx, task, "", after, None)?;
            }
            if let Some(objective) = change.objective {
                super::objectives::assign(tx, task, objective)?;
            }
            tx.execute(
                "INSERT INTO task_events(kind,task) VALUES('update',?)",
                [task],
            )?;
            Ok(task)
        })
        .map(|x| x.0)
    }

    /// Take a task out of the work. No worker may have it now.
    pub fn cancel(&mut self, task: i64, reason: &str, key: &str) -> Result<i64> {
        required(reason)?;
        self.write(None, key, json!(["cancel", task, reason]), |tx| {
            let run = match state(tx, task)? {
                Some((run, state)) if state != "stopped" => {
                    ensure!(
                        state != "closed",
                        "T{task} is accepted, and accepted work cannot be cancelled"
                    );
                    bail!("T{task} is {state} as R{run}. Stop that run first")
                }
                run => run,
            };
            let waiting = tx
                .prepare(
                    "SELECT d.task FROM task_dependencies d WHERE d.predecessor=?
                       AND NOT EXISTS (SELECT 1 FROM cancelled_tasks c WHERE c.task=d.task)
                     ORDER BY d.task",
                )?
                .query_map([task], |r| r.get::<_, i64>(0))?
                .map(|id| id.map(|id| format!("T{id}")))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                waiting.is_empty(),
                "{} would wait for T{task} for ever. Cancel those first, or change what they wait for with update --after",
                waiting.join(", ")
            );
            tx.execute(
                "INSERT INTO cancelled_tasks(task,reason) VALUES(?,?)",
                params![task, reason],
            )?;
            if let Some((run, _)) = run {
                stalls::settle(tx, run)?;
            }
            // Nothing about it needs the lead any more.
            tx.execute("UPDATE task_events SET seen=1 WHERE task=?", [task])?;
            Ok(task)
        })
        .map(|x| x.0)
    }
}
