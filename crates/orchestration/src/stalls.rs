//! Runs that stopped making progress. Whoever observes the sessions records it
//! here, once for each stall, and the lead reads it from the inbox and events.
use super::{Result, Store};
use rusqlite::{Connection, Row, Transaction, TransactionBehavior, params};

/// The kind of a wait for a usage limit. It is kept beside the stalls, because a
/// run is in one of these at a time, and makes events of its own.
pub const LIMIT: &str = "limit";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stall {
    pub kind: String,
    pub reason: String,
    /// The last lines of the session, written by the worker's program.
    pub screen: String,
    pub raised_ms: i64,
    /// When the usage limit resets that stopped the run.
    pub resets_ms: Option<i64>,
}

impl Stall {
    /// The worker waits for a usage limit and nothing is wrong with it.
    pub fn limit(&self) -> bool {
        self.kind == LIMIT
    }

    pub(super) fn read(row: &Row<'_>, at: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            kind: row.get(at)?,
            reason: row.get(at + 1)?,
            screen: row.get(at + 2)?,
            raised_ms: row.get(at + 3)?,
            resets_ms: row.get(at + 4)?,
        })
    }
}

/// The columns that `Stall::read` takes. A reader may come before the first
/// writer that knows of limits.
pub(super) fn columns(db: &Connection) -> Result<&'static str> {
    Ok(if db.column_exists(None, "run_stalls", "resets_ms")? {
        "s.kind,s.reason,s.screen,s.raised_ms,s.resets_ms"
    } else {
        "s.kind,s.reason,s.screen,s.raised_ms,NULL"
    })
}

pub(super) fn settle(db: &Connection, run: i64) -> Result<()> {
    db.execute(
        "UPDATE run_stalls SET cleared_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
         WHERE run=? AND cleared_ms IS NULL",
        [run],
    )?;
    Ok(())
}

fn raise(tx: &Transaction<'_>, run: i64, kind: &str, reason: &str, screen: &str) -> Result<()> {
    settle(tx, run)?;
    tx.execute(
        "INSERT INTO run_stalls(run,kind,reason,screen) VALUES(?,?,?,?)",
        params![run, kind, reason, screen],
    )?;
    Ok(())
}

impl Store {
    /// Record a stall of a run that is still in `state`. False when the run moved
    /// on since it was observed, or this stall is known already.
    pub fn stall(
        &mut self,
        run: i64,
        state: &str,
        kind: &str,
        reason: &str,
        screen: &str,
        resets_ms: Option<i64>,
    ) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let new = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN tasks t ON t.current_run=r.id
                           WHERE r.id=?1 AND r.state=?2)
                AND NOT EXISTS(SELECT 1 FROM run_stalls
                               WHERE run=?1 AND kind=?3 AND resets_ms IS ?4
                                 AND cleared_ms IS NULL)",
            params![run, state, kind, resets_ms],
            |row| row.get(0),
        )?;
        if new {
            raise(&tx, run, kind, reason, screen)?;
            tx.execute(
                "UPDATE run_stalls SET resets_ms=? WHERE run=? AND cleared_ms IS NULL",
                params![resets_ms, run],
            )?;
        }
        tx.commit()?;
        Ok(new)
    }

    /// Work goes on.
    pub fn end_stall(&mut self, run: i64) -> Result<()> {
        settle(&self.0, run)
    }

    /// The worker's process ended. Without a report the run stops, and the lead
    /// hears why. False when a report or a decision came first.
    pub fn ended(&mut self, run: i64, note: &str, screen: &str) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let unreported = tx.execute(super::EXIT, params![note, run])? == 1;
        if unreported {
            // The trigger that serves earlier supervisors may have raised it.
            let raised = tx.execute(
                "UPDATE run_stalls SET screen=? WHERE run=? AND kind='ended' AND cleared_ms IS NULL",
                params![screen, run],
            )?;
            if raised == 0 {
                raise(&tx, run, "ended", note, screen)?;
            }
        }
        tx.commit()?;
        Ok(unreported)
    }
}
