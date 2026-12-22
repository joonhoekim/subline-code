//! Committed task transitions for lead observers.
use crate::{Stall, Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Transaction, params};
use std::path::Path;

pub const BATCH_SIZE: i64 = 256;

/// Add the event log, or carry an earlier one over. Sequence numbers stay, so a
/// cursor saved before the upgrade still works. A program from before the upgrade
/// fires the new triggers and reads the same columns.
pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    let old = tx.table_exists(None, "task_events")?;
    if old && tx.column_exists(None, "task_events", "at_ms")? {
        return Ok(());
    }
    if old {
        let triggers = tx
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND name GLOB 'event_*'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for name in triggers {
            tx.execute_batch(&format!("DROP TRIGGER \"{name}\""))?;
        }
        tx.execute_batch("ALTER TABLE task_events RENAME TO earlier_events")?;
    }
    tx.execute_batch(include_str!("events.sql"))?;
    if old {
        tx.execute_batch(
            "INSERT INTO task_events(seq,kind,task,run,question,at_ms)
             SELECT seq,kind,task,run,question,NULL FROM earlier_events ORDER BY seq;
             DROP TABLE earlier_events",
        )?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub seq: i64,
    pub kind: String,
    pub task: i64,
    pub run: Option<i64>,
    pub question: Option<i64>,
    pub stall: Option<Stall>,
    pub message: Option<i64>,
    pub notice: Option<i64>,
    pub approval: Option<i64>,
}

/// Which events a reader wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Want {
    #[default]
    All,
    /// Only those the lead has to act on.
    Attention,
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
        self.events_of(after, root, Want::All)
    }

    pub fn events_of(&self, after: i64, root: Option<&Path>, want: Want) -> Result<Vec<Event>> {
        ensure!(after >= 0, "expected a non-negative event cursor");
        let root = root
            .map(|p| p.to_str().context("expected UTF-8 worktree path"))
            .transpose()?;
        let mut stmt = self.0.prepare_cached(
            "SELECT e.seq,e.kind,e.task,e.run,e.question,
                    s.kind,s.reason,s.screen,s.raised_ms,e.message,e.notice,e.approval
             FROM task_events e LEFT JOIN run_stalls s ON s.id=e.stall
             WHERE e.seq > ?1 AND (?2 IS NULL OR EXISTS (
               SELECT 1 FROM tasks t WHERE t.id=e.task AND t.root=?2
             )) AND (NOT ?4 OR e.kind IN ('ask','review','stall','unread','notice','approval','ready'))
             ORDER BY e.seq LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![after, root, BATCH_SIZE, want == Want::Attention],
            |row| {
                let stall: Option<String> = row.get(5)?;
                Ok(Event {
                    seq: row.get(0)?,
                    kind: row.get(1)?,
                    task: row.get(2)?,
                    run: row.get(3)?,
                    question: row.get(4)?,
                    stall: match stall {
                        Some(kind) => Some(Stall {
                            kind,
                            reason: row.get(6)?,
                            screen: row.get(7)?,
                            raised_ms: row.get(8)?,
                        }),
                        None => None,
                    },
                    message: row.get(9)?,
                    notice: row.get(10)?,
                    approval: row.get(11)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
