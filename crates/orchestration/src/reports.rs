//! What a worker says about its work: the report at its end, with the outcome
//! and the files, and short lines on the way there.
use super::{Result, Store, Worker, messages, required, tab_origin, validate_preview};
use anyhow::ensure;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::json;

/// A page to look at with a report.
#[derive(Clone, Copy, Debug, Default)]
pub enum Link<'a> {
    #[default]
    None,
    Page(&'a str),
    /// The address and the identity of a live tab.
    Tab(&'a str, &'a str),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report<'a> {
    pub result: &'a str,
    pub evidence: &'a str,
    /// The worker could not finish. `result` says why.
    pub failed: bool,
    /// Changed files, relative to the worktree.
    pub files: &'a [String],
    /// The absolute path of a longer report.
    pub file: Option<&'a str>,
    pub link: Link<'a>,
}

/// The parts of a report beside its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub failed: bool,
    pub files: Vec<String>,
    pub file: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub body: String,
    pub at_ms: i64,
}

/// Lines kept of a run.
const KEPT: i64 = 20;
pub const PROGRESS_LIMIT: usize = 300;
const MOST_FILES: usize = 2000;

pub(super) fn failed(db: &Connection, run: i64) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT failed FROM run_reports WHERE run=?")?
        .query_row([run], |r| r.get(0))
        .optional()?
        .unwrap_or(false))
}

pub(super) fn outcome(db: &Connection, run: i64) -> Result<Outcome> {
    // A reader may come before the first writer of this version.
    if !db.table_exists(None, "run_reports")? {
        return Ok(Outcome::default());
    }
    let row = db
        .prepare_cached("SELECT failed,file FROM run_reports WHERE run=?")?
        .query_row([run], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((failed, file)) = row else {
        return Ok(Outcome::default());
    };
    let mut stmt = db.prepare_cached("SELECT path FROM run_files WHERE run=? ORDER BY path")?;
    let files = stmt
        .query_map([run], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Outcome {
        failed,
        files,
        file,
    })
}

/// The oldest first.
pub(super) fn progress(db: &Connection, run: i64) -> Result<Vec<Progress>> {
    if !db.table_exists(None, "run_progress")? {
        return Ok(vec![]);
    }
    let mut stmt =
        db.prepare_cached("SELECT body,at_ms FROM run_progress WHERE run=? ORDER BY id")?;
    let rows = stmt.query_map([run], |r| {
        Ok(Progress {
            body: r.get(0)?,
            at_ms: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn save(tx: &Transaction<'_>, run: i64, report: &Report<'_>, origin: Option<&str>) -> Result<()> {
    match report.link {
        Link::None => {}
        // Older readers must never turn a missing live tab into a fresh navigation.
        Link::Tab(_, instance) => {
            tx.execute(
                "INSERT INTO run_tabs(run,url,instance) VALUES(?,?,?)",
                params![run, origin, instance],
            )?;
        }
        Link::Page(url) => {
            tx.execute(
                "INSERT INTO run_previews(run,url) VALUES(?,?)",
                params![run, url],
            )?;
        }
    }
    if report.failed || !report.files.is_empty() || report.file.is_some() {
        tx.execute(
            "INSERT INTO run_reports(run,failed,file) VALUES(?,?,?)",
            params![run, report.failed, report.file],
        )?;
    }
    for path in report.files {
        tx.execute(
            "INSERT OR IGNORE INTO run_files(run,path) VALUES(?,?)",
            params![run, path],
        )?;
    }
    Ok(())
}

impl Store {
    /// Hand the work over for review, finished or not.
    pub fn report(&mut self, m: &Worker<'_>, report: &Report<'_>, key: &str) -> Result<i64> {
        required(report.result)?;
        required(report.evidence)?;
        ensure!(
            report.files.len() <= MOST_FILES,
            "name up to {MOST_FILES} files. Put a longer list into the report file"
        );
        let mut origin = None;
        let mut payload = vec![
            json!("finish"),
            json!(report.result),
            json!(report.evidence),
        ];
        match report.link {
            Link::None => {}
            Link::Page(url) => {
                validate_preview(url)?;
                payload.push(json!(url));
            }
            Link::Tab(url, instance) => {
                ensure!(
                    instance.len() == 64 && instance.bytes().all(|b| b.is_ascii_hexdigit()),
                    "invalid tab identity"
                );
                let url = origin.insert(tab_origin(url)?);
                validate_preview(url)?;
                payload.extend([json!(url), json!(instance)]);
            }
        }
        // A plain report keeps the receipt it had before these parts.
        if report.failed || !report.files.is_empty() || report.file.is_some() {
            payload.push(json!({
                "failed": report.failed, "files": report.files, "file": report.file,
            }));
        }
        self.write(Some(m), key, payload.into(), |tx| {
            m.active(tx)?;
            ensure!(
                messages::unread(tx, m.run)? == 0,
                "the lead sent an instruction. Read it with the instructions command before finish"
            );
            // Before the state, so that whoever sees the event sees all of it.
            save(tx, m.run, report, origin.as_deref())?;
            let n = tx.execute(
                "UPDATE runs SET state='review',result=?,evidence=? WHERE id=?
            AND NOT EXISTS(SELECT 1 FROM questions WHERE run=? AND acknowledged=0)",
                params![report.result, report.evidence, m.run, m.run],
            )?;
            ensure!(n == 1, "outstanding decisions must be acknowledged");
            Ok(m.run)
        })
        .map(|x| x.0)
    }

    /// Where the worker is, on one line. It shows that the worker is at work.
    pub fn progress(&mut self, m: &Worker<'_>, body: &str) -> Result<()> {
        ensure!(
            !body.trim().is_empty() && body.len() <= PROGRESS_LIMIT && !body.contains('\n'),
            "expected one line of up to {PROGRESS_LIMIT} bytes"
        );
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        m.check(&tx)?;
        m.active(&tx)?;
        tx.execute(
            "INSERT INTO run_progress(run,body) VALUES(?,?)",
            params![m.run, body],
        )?;
        tx.execute(
            "DELETE FROM run_progress WHERE run=?1 AND id NOT IN
               (SELECT id FROM run_progress WHERE run=?1 ORDER BY id DESC LIMIT ?2)",
            params![m.run, KEPT],
        )?;
        super::stalls::settle(&tx, m.run)?;
        tx.commit()?;
        Ok(())
    }

    /// Where the agent of a run keeps its conversation. The last one counts.
    pub fn keep_record(
        &mut self,
        run: i64,
        transcript: Option<&str>,
        resume: Option<&str>,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO run_records(run,transcript,resume) VALUES(?1,?2,?3)
             ON CONFLICT(run) DO UPDATE SET transcript=?2,resume=?3
             WHERE transcript IS NOT ?2 OR resume IS NOT ?3",
            params![run, transcript, resume],
        )?;
        Ok(())
    }

    /// The conversation file and the command that opens it again.
    pub fn record_of(&self, run: i64) -> Result<(Option<String>, Option<String>)> {
        Ok(self
            .0
            .query_row(
                "SELECT transcript,resume FROM run_records WHERE run=?",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
    }
}
