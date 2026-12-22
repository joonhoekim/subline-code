//! Requests for permission that a worker's agent waits at. They go to the lead
//! of its tree, and to nobody else.
use super::{InboxItem, InboxKind, Result, Store};
use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub id: i64,
    pub run: i64,
    /// Its number in the daemon of the run.
    pub request: u64,
    /// Changes with anything about the request.
    pub mark: String,
    pub summary: String,
    pub raised_ms: i64,
    pub shown: bool,
    pub over: bool,
}

/// A request that is held now.
pub struct Held {
    pub request: u64,
    pub mark: String,
    pub summary: String,
}

const COLUMNS: &str = "a.id,a.run,a.request,a.mark,a.summary,a.raised_ms,
    a.shown_ms IS NOT NULL,a.over_ms IS NOT NULL";

fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: r.get(0)?,
        run: r.get(1)?,
        request: r.get::<_, i64>(2)? as u64,
        mark: r.get(3)?,
        summary: r.get(4)?,
        raised_ms: r.get(5)?,
        shown: r.get(6)?,
        over: r.get(7)?,
    })
}

pub(super) fn open(db: &Connection, roots: Option<&str>) -> Result<Vec<InboxItem>> {
    let mut stmt = db.prepare_cached(&format!(
        "SELECT {COLUMNS},t.id,t.root,t.goal,t.owner
         FROM run_approvals a JOIN runs r ON r.id=a.run JOIN tasks t ON t.current_run=r.id
         WHERE a.over_ms IS NULL AND r.state='running'
           AND (?1 IS NULL OR t.root IN (SELECT value FROM json_each(?1)))
         ORDER BY a.id"
    ))?;
    let rows = stmt.query_map([roots], |r| {
        Ok(InboxItem {
            run: r.get(1)?,
            kind: InboxKind::Approval(read(r)?),
            task: r.get(8)?,
            root: PathBuf::from(r.get::<_, String>(9)?),
            goal: r.get(10)?,
            owner: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// Record what a run waits at now. What is no longer held is over.
    pub fn hold_approvals(&mut self, run: i64, held: &[Held]) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let marks: Vec<_> = held.iter().map(|h| &h.mark).collect();
        tx.execute(
            "UPDATE run_approvals SET over_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
             WHERE run=?1 AND over_ms IS NULL AND mark NOT IN (SELECT value FROM json_each(?2))",
            params![run, serde_json::to_string(&marks)?],
        )?;
        for h in held {
            tx.execute(
                "INSERT OR IGNORE INTO run_approvals(run,request,mark,summary)
                 SELECT ?1,?2,?3,?4 FROM runs WHERE id=?1 AND state='running'",
                params![run, h.request as i64, h.mark, h.summary],
            )?;
            // A hook that connected again after a restart holds the same one.
            tx.execute(
                "UPDATE run_approvals SET over_ms=NULL WHERE run=? AND request=? AND mark=?",
                params![run, h.request as i64, h.mark],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Requests of runs that still wait, oldest first.
    pub fn open_approvals(&self) -> Result<Vec<Approval>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM run_approvals a JOIN runs r ON r.id=a.run
             WHERE a.over_ms IS NULL AND r.state='running' ORDER BY a.id"
        );
        let mut stmt = self.0.prepare_cached(&sql)?;
        let rows = stmt.query_map([], read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn oldest_approval(&self, run: i64) -> Result<Option<(i64, String)>> {
        Ok(self
            .0
            .query_row(
                "SELECT id,summary FROM run_approvals WHERE run=? AND over_ms IS NULL
                 ORDER BY id LIMIT 1",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn approval(&self, id: i64) -> Result<Approval> {
        let sql = format!("SELECT {COLUMNS} FROM run_approvals a WHERE a.id=?");
        self.0
            .query_row(&sql, [id], read)
            .optional()?
            .with_context(|| format!("unknown request P{id}, see slc task approvals"))
    }

    /// The lead has seen all of it.
    pub fn show_approval(&mut self, id: i64) -> Result<()> {
        self.0.execute(
            "UPDATE run_approvals SET shown_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
             WHERE id=? AND shown_ms IS NULL",
            [id],
        )?;
        Ok(())
    }

    pub fn end_approval(&mut self, id: i64) -> Result<()> {
        self.0.execute(
            "UPDATE run_approvals SET over_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
             WHERE id=? AND over_ms IS NULL",
            [id],
        )?;
        Ok(())
    }

    /// Who leads the tree of this run.
    pub fn lead_of(&self, run: i64) -> Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT l.lead FROM run_roots rr JOIN run_leads l ON l.root_run=rr.root
                 WHERE rr.run=?",
                [run],
                |r| r.get(0),
            )
            .optional()?)
    }
}
