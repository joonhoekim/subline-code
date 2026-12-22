//! What a worker tells without needing an answer, and whether its messages may
//! reach the user.
use super::{InboxItem, InboxKind, Result, Store, Worker, required};
use rusqlite::{Connection, params};
use serde_json::json;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: i64,
    pub body: String,
    pub sent_ms: i64,
}

/// Those no lead has read, except for work that is accepted.
pub(super) fn unread(db: &Connection, roots: Option<&str>) -> Result<Vec<InboxItem>> {
    let mut stmt = db.prepare_cached(
        "SELECT t.id,r.id,t.root,t.goal,t.owner,n.id,n.body,n.sent_ms
         FROM run_notices n JOIN runs r ON r.id=n.run JOIN tasks t ON t.current_run=r.id
         WHERE n.read_ms IS NULL AND r.state!='closed'
           AND (?1 IS NULL OR t.root IN (SELECT value FROM json_each(?1)))
         ORDER BY n.id",
    )?;
    let rows = stmt.query_map([roots], |r| {
        Ok(InboxItem {
            task: r.get(0)?,
            run: r.get(1)?,
            root: PathBuf::from(r.get::<_, String>(2)?),
            goal: r.get(3)?,
            owner: r.get(4)?,
            kind: InboxKind::Notice(Notice {
                id: r.get(5)?,
                body: r.get(6)?,
                sent_ms: r.get(7)?,
            }),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// Leave a message for the lead.
    pub fn notice(&mut self, worker: &Worker<'_>, body: &str, key: &str) -> Result<i64> {
        required(body)?;
        self.write(Some(worker), key, json!(["notice", body]), |tx| {
            worker.active(tx)?;
            tx.execute(
                "INSERT INTO run_notices(run,body) VALUES(?,?)",
                params![worker.run, body],
            )?;
            Ok(tx.last_insert_rowid())
        })
        .map(|x| x.0)
    }

    /// The lead has read these. Those of other leads stay as they are.
    pub fn read_notices(&mut self, lead: i64, ids: &[i64]) -> Result<()> {
        let tx = self.0.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE run_notices SET read_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
                 WHERE id=?2 AND read_ms IS NULL
                   AND run IN (SELECT rr.run FROM run_roots rr
                               JOIN run_leads l ON l.root_run=rr.root WHERE l.lead=?1)",
                [lead, *id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether the lead lets this run and everything around it in its tree
    /// send messages to the user.
    pub fn may_notify(&self, run: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_notify n JOIN run_roots rr ON rr.root=n.root_run
                           WHERE rr.run=?)",
            [run],
            |r| r.get(0),
        )?)
    }

    pub fn allow_notify(&mut self, run: i64, allow: bool) -> Result<()> {
        self.task_for_run(run)?;
        let sql = if allow {
            "INSERT OR IGNORE INTO run_notify SELECT root FROM run_roots WHERE run=?"
        } else {
            "DELETE FROM run_notify WHERE root_run=(SELECT root FROM run_roots WHERE run=?)"
        };
        self.0.execute(sql, [run])?;
        Ok(())
    }
}
