//! Instructions from the lead to a running worker, and whether they were read.
use super::{Result, Store, Worker, required};
use anyhow::ensure;
use rusqlite::{Connection, Row, TransactionBehavior, params};
use serde_json::json;

/// How long an instruction may stay unread before the lead hears of it.
pub const UNREAD_MS: i64 = 300_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub body: String,
    pub sent_ms: i64,
    /// A line in the session pointed to it.
    pub typed: bool,
    pub read: bool,
}

const COLUMNS: &str = "id,body,sent_ms,typed_ms IS NOT NULL,read_ms IS NOT NULL";

fn message(row: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        body: row.get(1)?,
        sent_ms: row.get(2)?,
        typed: row.get(3)?,
        read: row.get(4)?,
    })
}

pub(super) fn of_run(db: &Connection, run: i64) -> Result<Vec<Message>> {
    let mut stmt = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM run_messages WHERE run=? ORDER BY id"
    ))?;
    let rows = stmt.query_map([run], message)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn unread(db: &Connection, run: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT count(*) FROM run_messages WHERE run=? AND read_ms IS NULL",
        [run],
        |row| row.get(0),
    )?)
}

impl Store {
    pub fn tell(&mut self, run: i64, body: &str, key: &str) -> Result<i64> {
        required(body)?;
        self.write(None, key, json!(["tell", run, body]), |tx| {
            let n = tx.execute(
                "INSERT INTO run_messages(run,body)
                 SELECT r.id,?2 FROM runs r JOIN tasks t ON t.current_run=r.id
                 WHERE r.id=?1 AND r.state IN ('starting','running')",
                params![run, body],
            )?;
            ensure!(
                n == 1,
                "R{run} is not running. A report under review is accepted or stopped, and a stopped task starts again"
            );
            Ok(tx.last_insert_rowid())
        })
        .map(|x| x.0)
    }

    /// Instructions this worker has not read, the oldest first.
    pub fn unread(&self, worker: &Worker<'_>) -> Result<Vec<Message>> {
        worker.check(&self.0)?;
        let mut all = of_run(&self.0, worker.run)?;
        all.retain(|m| !m.read);
        Ok(all)
    }

    /// These were written to the worker's output.
    pub fn read(&mut self, worker: &Worker<'_>, messages: &[Message]) -> Result<()> {
        // A transaction that reads first does not wait for its turn to write.
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        worker.check(&tx)?;
        for message in messages {
            tx.execute(
                "UPDATE run_messages SET read_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
                 WHERE id=? AND run=? AND read_ms IS NULL",
                params![message.id, worker.run],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Runs with instructions that nothing in their session points to yet.
    pub fn untyped(&self) -> Result<Vec<i64>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT DISTINCT m.run FROM run_messages m JOIN runs r ON r.id=m.run
             WHERE m.read_ms IS NULL AND m.typed_ms IS NULL AND r.state='running'",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Claim the line for a run just before it is typed. False when it needs none
    /// any more, or another command types it.
    pub fn claim_line(&mut self, run: i64) -> Result<bool> {
        Ok(self.0.execute(
            "UPDATE run_messages SET typed_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
             WHERE run=? AND read_ms IS NULL AND typed_ms IS NULL",
            [run],
        )? > 0)
    }

    /// The line claimed since `since_ms` was not typed, so a later look tries again.
    pub fn unclaim_line(&mut self, run: i64, since_ms: i64) -> Result<()> {
        self.0.execute(
            "UPDATE run_messages SET typed_ms=NULL
             WHERE run=? AND read_ms IS NULL AND typed_ms>=?",
            [run, since_ms],
        )?;
        Ok(())
    }

    /// Raise instructions that stayed unread for too long, once each.
    pub fn raise_unread(&mut self, now_ms: i64) -> Result<()> {
        self.0.execute(
            "UPDATE run_messages SET overdue=1
             WHERE overdue=0 AND read_ms IS NULL AND sent_ms<=?
               AND run IN (SELECT id FROM runs WHERE state IN ('starting','running'))",
            [now_ms - UNREAD_MS],
        )?;
        Ok(())
    }
}
