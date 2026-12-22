//! What several tasks are for, so that a lead can look at one piece of work.
use super::{Result, Store, required};
use anyhow::ensure;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Objective {
    pub id: i64,
    pub title: String,
    /// How many of its tasks are in each state, as `Task::state` names them.
    pub tasks: BTreeMap<String, u32>,
}

impl Objective {
    /// Whether a task of it can still change.
    pub fn open(&self) -> bool {
        self.tasks.is_empty() || self.tasks.keys().any(|s| s != "closed" && s != "cancelled")
    }
}

fn known(db: &Connection, id: i64) -> Result<()> {
    let known: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM objectives WHERE id=?)",
        [id],
        |r| r.get(0),
    )?;
    ensure!(
        known,
        "unknown objective O{id}. See slc task objective list"
    );
    Ok(())
}

pub(super) fn assign(tx: &Transaction<'_>, task: i64, objective: Option<i64>) -> Result<()> {
    let Some(objective) = objective else {
        tx.execute("DELETE FROM task_objectives WHERE task=?", [task])?;
        return Ok(());
    };
    known(tx, objective)?;
    tx.execute(
        "INSERT OR REPLACE INTO task_objectives(task,objective) VALUES(?,?)",
        params![task, objective],
    )?;
    Ok(())
}

pub(super) fn of_task(db: &Connection, task: i64) -> Result<Option<i64>> {
    // A reader may come before the first writer of this version.
    if !db.table_exists(None, "task_objectives")? {
        return Ok(None);
    }
    Ok(db
        .prepare_cached("SELECT objective FROM task_objectives WHERE task=?")?
        .query_row([task], |r| r.get(0))
        .optional()?)
}

impl Store {
    pub fn new_objective(&mut self, title: &str, key: &str) -> Result<i64> {
        required(title)?;
        self.write(None, key, json!(["objective", title]), |tx| {
            tx.execute("INSERT INTO objectives(title) VALUES(?)", [title])?;
            Ok(tx.last_insert_rowid())
        })
        .map(|x| x.0)
    }

    /// The tasks of an objective, those delegated from them included.
    pub fn tasks_of(&self, objective: i64) -> Result<BTreeSet<i64>> {
        known(&self.0, objective)?;
        let mut stmt = self
            .0
            .prepare_cached("SELECT task FROM task_objectives WHERE objective=?")?;
        let rows = stmt.query_map([objective], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest first.
    pub fn objectives(&self) -> Result<Vec<Objective>> {
        let tx = self.0.unchecked_transaction()?;
        let mut all = tx
            .prepare("SELECT id,title FROM objectives ORDER BY id DESC")?
            .query_map([], |r| {
                Ok(Objective {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    tasks: BTreeMap::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for objective in &mut all {
            let ids = tx
                .prepare_cached("SELECT task FROM task_objectives WHERE objective=?")?
                .query_map([objective.id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for id in ids {
                let state = super::read::load(&tx, id)?.state().to_owned();
                *objective.tasks.entry(state).or_default() += 1;
            }
        }
        Ok(all)
    }
}
