//! Committed task transitions for lead observers.
use crate::{Scope, Stall, Store, stalls};
use anyhow::{Result, ensure};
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

/// Every kind of event.
pub const KINDS: &[&str] = &[
    "create",
    "update",
    "cancelled",
    "ready",
    "start",
    "register",
    "ask",
    "reply",
    "delivery",
    "ack",
    "tell",
    "read",
    "unread",
    "notice",
    "approval",
    "stall",
    "limit",
    "review",
    "accepted",
    "stopped",
];

/// Those the lead has to act on.
pub const ATTENTION: &[&str] = &[
    "ask", "review", "stall", "limit", "unread", "notice", "approval", "ready",
];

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
        let scope = Scope {
            root: root.map(Path::to_owned),
            ..Scope::default()
        };
        self.events_of(after, &scope, None)
    }

    /// Those of some kinds, or of all with None.
    pub fn events_of(
        &self,
        after: i64,
        scope: &Scope,
        kinds: Option<&[String]>,
    ) -> Result<Vec<Event>> {
        ensure!(after >= 0, "expected a non-negative event cursor");
        let root = scope.root.as_deref().map(crate::utf8).transpose()?;
        let kinds = kinds.map(serde_json::to_string).transpose()?;
        let stall = stalls::columns(&self.0)?;
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT e.seq,e.kind,e.task,e.run,e.question,
                    e.message,e.notice,e.approval,{stall}
             FROM task_events e LEFT JOIN run_stalls s ON s.id=e.stall
             WHERE e.seq > ?1 AND (?2 IS NULL OR EXISTS (
               SELECT 1 FROM tasks t WHERE t.id=e.task AND t.root=?2
             )) AND (?4 IS NULL OR e.kind IN (SELECT value FROM json_each(?4)))
             AND (?5 IS NULL OR e.task IN (SELECT task FROM task_objectives WHERE objective=?5))
             ORDER BY e.seq LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![after, root, BATCH_SIZE, kinds, scope.objective],
            |row| {
                let stall: Option<String> = row.get(8)?;
                Ok(Event {
                    seq: row.get(0)?,
                    kind: row.get(1)?,
                    task: row.get(2)?,
                    run: row.get(3)?,
                    question: row.get(4)?,
                    stall: match stall {
                        Some(_) => Some(Stall::read(row, 8)?),
                        None => None,
                    },
                    message: row.get(5)?,
                    notice: row.get(6)?,
                    approval: row.get(7)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
