//! Committed task transitions for lead observers.
use crate::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use std::path::Path;

pub const BATCH_SIZE: i64 = 256;

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub seq: i64,
    pub kind: String,
    pub task: i64,
    pub run: Option<i64>,
    pub question: Option<i64>,
}

impl Store {
    /// Highest committed sequence, or zero before the first transition.
    pub fn event_tail(&self) -> Result<i64> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT coalesce(max(seq),0) FROM task_events")?;
        Ok(stmt.query_row([], |row| row.get(0))?)
    }

    /// Return up to BATCH_SIZE events after the exclusive cursor, optionally
    /// limited to a canonical worktree. Resume from the last returned sequence.
    pub fn events(&self, after: i64, root: Option<&Path>) -> Result<Vec<Event>> {
        ensure!(after >= 0, "expected a non-negative event cursor");
        let root = root
            .map(|p| p.to_str().context("expected UTF-8 worktree path"))
            .transpose()?;
        let mut stmt = self.0.prepare_cached(
            "SELECT seq,kind,task,run,question FROM task_events e
             WHERE seq > ?1 AND (?2 IS NULL OR EXISTS (
               SELECT 1 FROM tasks t WHERE t.id=e.task AND t.root=?2
             ))
             ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![after, root, BATCH_SIZE], |row| {
            Ok(Event {
                seq: row.get(0)?,
                kind: row.get(1)?,
                task: row.get(2)?,
                run: row.get(3)?,
                question: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
