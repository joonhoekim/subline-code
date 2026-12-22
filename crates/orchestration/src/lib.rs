//! Local task coordination. Only the successful claimant receives a launch ticket.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
    time::Duration,
};

mod approvals;
pub mod artifacts;
mod changes;
mod delegation;
pub use delegation::{Child, DEFAULT_MAX_WORKERS};
mod dependencies;
pub mod events;
mod messages;
mod notices;
mod objectives;
mod preview;
mod read;
mod reports;
mod stalls;
mod supervision;
mod waking;
pub use approvals::{Approval, Held};
pub use changes::{Cancelled, Change};
pub use dependencies::Dependency;
pub use messages::{Message, UNREAD_MS};
pub use notices::Notice;
pub use objectives::Objective;
pub use preview::{browser_origin, tab_origin, validate_preview};
pub use read::{InboxItem, InboxKind, Question, Run, Task};
pub use reports::{Link, Outcome, PROGRESS_LIMIT, Progress, Report};
pub use stalls::{LIMIT, Stall};
pub use supervision::{Assigned, Place, Scope};
pub use waking::Waking;

pub struct Store(Connection);
pub struct Worker<'a> {
    pub run: i64,
    pub session: &'a str,
    pub token: &'a str,
}
pub struct Assignment<'a> {
    pub root: &'a Path,
    pub goal: &'a str,
    pub owner: &'a str,
    pub files: &'a str,
    pub expected: &'a str,
}
/// What starts, and where.
#[derive(Clone, Copy, Debug)]
pub struct Start<'a> {
    pub task: i64,
    pub command: &'a [String],
    pub max_workers: Option<u32>,
    /// The branch of a worktree that is created for this start.
    pub branch: Option<&'a str>,
    /// That worktree, once it is there.
    pub root: Option<&'a Path>,
}

pub struct Claim {
    pub id: i64,
    pub ticket: Option<String>,
}

pub fn random_key() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("randomness: {e}"))?;
    Ok(hex::encode(bytes))
}

/// A name for some bytes that fits a file name.
pub fn fingerprint(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// The longest goal, answer or report.
pub const TEXT_LIMIT: usize = 65536;

fn required(s: &str) -> Result<()> {
    ensure!(
        !s.trim().is_empty() && s.len() <= TEXT_LIMIT,
        "expected 1 to {TEXT_LIMIT} bytes of text, got {}",
        s.len()
    );
    Ok(())
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().context("expected UTF-8 worktree path")
}

const EXIT: &str = "UPDATE runs SET state='stopped',decision=?,ticket=NULL
    WHERE id=? AND state IN ('starting','running')";
const FILE: &str = "tasks.sqlite3";
/// What the same request answered before.
fn receipt(
    db: &Connection,
    actor: &str,
    key: &str,
    payload: &serde_json::Value,
) -> Result<Option<i64>> {
    let old = db
        .query_row(
            "SELECT payload,response FROM requests WHERE actor=? AND key=?",
            params![actor, key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((prior, response)) = old else {
        return Ok(None);
    };
    ensure!(
        prior == hash(&payload.to_string()),
        "request ID already used for different input"
    );
    Ok(Some(response))
}

impl Start<'_> {
    fn payload(&self) -> Result<serde_json::Value> {
        ensure!(!self.command.is_empty(), "missing worker command");
        ensure!(
            self.max_workers != Some(0),
            "max-workers must include at least the initial worker"
        );
        let (task, command) = (self.task, self.command);
        Ok(match (self.branch, self.max_workers) {
            (Some(branch), limit) => json!(["start", task, command, limit, branch]),
            (None, Some(limit)) => json!(["start", task, command, limit]),
            (None, None) => json!(["start", task, command]),
        })
    }

    fn claim(&self, tx: &Transaction<'_>, ticket: &str) -> Result<i64> {
        let task = self.task;
        let state = tx
            .query_row(
                "SELECT coalesce(r.state,'pending') FROM tasks t
                 LEFT JOIN runs r ON r.id=t.current_run WHERE t.id=?",
                [task],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .with_context(|| format!("unknown task T{task}"))?;
        ensure!(
            matches!(state.as_str(), "pending" | "stopped"),
            "task is {state}, cannot start another run"
        );
        ensure!(
            changes::cancelled(tx, task)?.is_none(),
            "T{task} was cancelled"
        );
        if self.branch.is_some() {
            let stays: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE task=?1)
                     OR EXISTS(SELECT 1 FROM task_dependencies WHERE task=?1 AND follow_up IS NOT NULL)",
                [task],
                |r| r.get(0),
            )?;
            ensure!(
                !stays,
                "T{task} already has its worktree. Start it without --worktree, or give the work to a new task"
            );
        }
        dependencies::check(tx, task)?;
        let run = Store::start_run(tx, task, ticket)?;
        if let Some(limit) = self.max_workers {
            ensure!(
                tx.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM delegations WHERE task=?)",
                    [task],
                    |r| r.get::<_, bool>(0)
                )?,
                "a delegated task inherits its root limit"
            );
            tx.execute(
                "INSERT INTO worker_limits(root_run,max_workers) VALUES(?,?)",
                params![run, limit],
            )?;
        }
        Ok(run)
    }
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = dir.symlink_metadata()?;
        ensure!(
            meta.is_dir(),
            "{} is not a folder of its own",
            dir.display()
        );
        ensure!(
            meta.mode() & 0o077 == 0,
            "Other users can enter {0}. Run chmod 700 {0}",
            dir.display()
        );
        let mut db = Connection::open_with_flags(
            dir.join(FILE),
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        // Serialize initialisation when two commands create the first database together.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            tx.execute_batch(include_str!("schema.sql"))?
        } else {
            ensure!(
                version == 1,
                "the task database has format {version}, which a newer slc wrote. This slc reads format 1. Update it, or use the slc that wrote the database"
            )
        }
        // Keep version 1 so workers launched before the upgrade can still report.
        if !tx.table_exists(None, "task_dependencies")? {
            tx.execute_batch(include_str!("dependencies.sql"))?;
        }
        if !tx.table_exists(None, "delegations")? {
            tx.execute_batch(include_str!("delegation.sql"))?;
        }
        if !tx.table_exists(None, "run_processes")? {
            tx.execute_batch(include_str!("supervision.sql"))?;
        }
        events::install(&tx)?;
        if !tx.table_exists(None, "run_notices")? {
            tx.execute_batch(include_str!("notices.sql"))?;
        }
        if !tx.table_exists(None, "run_approvals")? {
            tx.execute_batch(include_str!("approvals.sql"))?;
        }
        if !tx.table_exists(None, "cancelled_tasks")? {
            tx.execute_batch(include_str!("changes.sql"))?;
        }
        if !tx.table_exists(None, "objectives")? {
            tx.execute_batch(include_str!("objectives.sql"))?;
        }
        if !tx.table_exists(None, "run_reports")? {
            tx.execute_batch(include_str!("reports.sql"))?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS run_previews (
                run INTEGER PRIMARY KEY REFERENCES runs(id),
                url TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS run_tabs (
                run INTEGER PRIMARY KEY REFERENCES runs(id),
                url TEXT NOT NULL,
                instance TEXT NOT NULL UNIQUE
            )",
        )?;
        tx.commit()?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self(db))
    }
    /// For a view that asks again soon and must not wait.
    pub fn reader(dir: &Path) -> Result<Option<Self>> {
        Self::reader_within(dir, Duration::from_millis(25))
    }

    /// For a command, which fails for good when a writer is in the way.
    pub fn patient_reader(dir: &Path) -> Result<Option<Self>> {
        Self::reader_within(dir, Duration::from_secs(5))
    }

    fn reader_within(dir: &Path, patience: Duration) -> Result<Option<Self>> {
        let path = dir.join(FILE);
        if !path.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(patience)?;
        Ok(Some(Self(db)))
    }

    // The receipt and its effect commit together. A replay must never dispatch again.
    fn write(
        &mut self,
        caller: Option<&Worker<'_>>,
        key: &str,
        payload: serde_json::Value,
        apply: impl FnOnce(&Transaction<'_>) -> Result<i64>,
    ) -> Result<(i64, bool)> {
        required(key)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor = if let Some(m) = caller {
            m.check(&tx)?;
            format!("run:{}", m.run)
        } else {
            "lead".to_owned()
        };
        if let Some(response) = receipt(&tx, &actor, key, &payload)? {
            return Ok((response, false));
        }
        let response = apply(&tx)?;
        tx.execute(
            "INSERT INTO requests VALUES(?,?,?,?)",
            params![actor, key, hash(&payload.to_string()), response],
        )?;
        tx.commit()?;
        Ok((response, true))
    }

    pub fn create(&mut self, a: Assignment<'_>, key: &str) -> Result<i64> {
        self.create_after(a, &[], None, key)
    }

    /// Wait for all named tasks. Only a closed run in this worktree can be a follow-up source.
    pub fn create_after(
        &mut self,
        a: Assignment<'_>,
        after: &[i64],
        follow_up: Option<i64>,
        key: &str,
    ) -> Result<i64> {
        self.create_in(a, after, follow_up, None, key)
    }

    /// The same as a part of an objective. A follow-up is in that of its source
    /// unless another one is named.
    pub fn create_in(
        &mut self,
        a: Assignment<'_>,
        after: &[i64],
        follow_up: Option<i64>,
        objective: Option<i64>,
        key: &str,
    ) -> Result<i64> {
        let root = a.root.canonicalize()?;
        ensure!(root.is_dir(), "invalid worktree");
        let path = root.to_str().context("expected UTF-8 worktree path")?;
        let Assignment {
            goal,
            owner,
            files,
            expected,
            ..
        } = a;
        for text in [goal, owner, files, expected] {
            required(text)?
        }
        let after = after.iter().copied().collect::<BTreeSet<_>>();
        let payload = if objective.is_some() {
            json!([
                "create", path, goal, owner, files, expected, after, follow_up, objective
            ])
        } else if after.is_empty() && follow_up.is_none() {
            json!(["create", path, goal, owner, files, expected])
        } else {
            json!([
                "create", path, goal, owner, files, expected, after, follow_up
            ])
        };
        self.write(None, key, payload, |tx| {
            tx.execute(
                "INSERT INTO tasks(root,goal,owner,files,expected) VALUES(?,?,?,?,?)",
                params![path, goal, owner, files, expected],
            )?;
            let id = tx.last_insert_rowid();
            dependencies::attach(tx, id, path, after, follow_up)?;
            if objective.is_some() {
                objectives::assign(tx, id, objective)?;
            }
            Ok(id)
        })
        .map(|x| x.0)
    }

    pub fn claim(&mut self, task: i64, command: &[String], key: &str) -> Result<Claim> {
        self.claim_with_limit(task, command, None, key)
    }

    pub fn claim_with_limit(
        &mut self,
        task: i64,
        command: &[String],
        max_workers: Option<u32>,
        key: &str,
    ) -> Result<Claim> {
        let start = Start {
            task,
            command,
            max_workers,
            branch: None,
            root: None,
        };
        self.start(&start, key)
    }

    pub fn start(&mut self, start: &Start<'_>, key: &str) -> Result<Claim> {
        let ticket = random_key()?;
        let root = start.root.map(Path::canonicalize).transpose()?;
        let (id, fresh) = self.write(None, key, start.payload()?, |tx| {
            if let Some(root) = &root {
                tx.execute(
                    "UPDATE tasks SET root=? WHERE id=?",
                    params![utf8(root)?, start.task],
                )?;
            }
            start.claim(tx, &ticket)
        })?;
        self.launch_claim(start.task, id, ticket, fresh)
    }

    /// Whether `start` has something to do, with an error when it cannot. False
    /// when this request started the task before.
    pub fn can_start(&mut self, start: &Start<'_>, key: &str) -> Result<bool> {
        let payload = start.payload()?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if receipt(&tx, "lead", key, &payload)?.is_some() {
            return Ok(false);
        }
        // Dropped with the transaction.
        start.claim(&tx, "")?;
        Ok(true)
    }

    fn start_run(tx: &Transaction<'_>, task: i64, ticket: &str) -> Result<i64> {
        tx.execute(
            "INSERT INTO runs(task,state,ticket) VALUES(?,'starting',?)",
            params![task, hash(ticket)],
        )?;
        let run = tx.last_insert_rowid();
        tx.execute(
            "UPDATE tasks SET current_run=? WHERE id=?",
            params![run, task],
        )?;
        Ok(run)
    }

    fn launch_claim(&self, task: i64, id: i64, ticket: String, fresh: bool) -> Result<Claim> {
        if !fresh {
            let state: String =
                self.0
                    .query_row("SELECT state FROM runs WHERE id=?", [id], |r| r.get(0))?;
            ensure!(
                state != "starting",
                "R{id} launch unconfirmed. Check task show T{task} before retiring this run"
            );
            ensure!(
                state != "stopped",
                "R{id} stopped. Inspect task show T{task} before a new attempt"
            );
        }
        Ok(Claim {
            id,
            ticket: fresh.then_some(ticket),
        })
    }

    /// Consume the ticket before any worker program starts. The worker receives
    /// a different credential, so a repeated bootstrap cannot take over.
    pub fn register(&mut self, run: i64, ticket: &str, session: &str) -> Result<String> {
        required(session)?;
        let token = random_key()?;
        let n = self.0.execute(
            "UPDATE runs SET session=?,member=?,ticket=NULL,state='running'
        WHERE id=? AND ticket=? AND state='starting' AND id IN (SELECT current_run FROM tasks)",
            params![session, hash(&token), run, hash(ticket)],
        )?;
        ensure!(n == 1, "launch ticket expired or invalid");
        Ok(token)
    }

    pub fn ask(&mut self, m: &Worker<'_>, body: &str, key: &str) -> Result<i64> {
        required(body)?;
        self.write(Some(m), key, json!(["ask", body]), |tx| {
            m.active(tx)?;
            tx.execute(
                "INSERT INTO questions(run,body) VALUES(?,?)",
                params![m.run, body],
            )?;
            Ok(tx.last_insert_rowid())
        })
        .map(|x| x.0)
    }

    pub fn reply(&mut self, q: i64, body: &str, key: &str) -> Result<i64> {
        required(body)?;
        self.write(None, key, json!(["reply", q, body]), |tx| {
            let n = tx.execute(
                "UPDATE questions SET answer=? WHERE id=? AND answer IS NULL AND run IN
                 (SELECT r.id FROM runs r JOIN tasks t ON t.current_run=r.id
                  WHERE r.state='running')",
                params![body, q],
            )?;
            ensure!(n == 1, "question absent, answered or no longer active");
            Ok(q)
        })
        .map(|x| x.0)
    }

    pub fn receive(&mut self, m: &Worker<'_>, q: i64) -> Result<Option<String>> {
        let tx = self.0.transaction()?;
        m.check(&tx)?;
        m.active(&tx)?;
        let answer = tx
            .query_row(
                "SELECT answer FROM questions WHERE id=? AND run=?",
                params![q, m.run],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .with_context(|| format!("unknown question Q{q} for this run"))?;
        tx.commit()?;
        Ok(answer)
    }

    pub fn delivered(&mut self, m: &Worker<'_>, q: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        m.check(&tx)?;
        m.active(&tx)?;
        ensure!(
            tx.execute(
                "UPDATE questions SET delivered=1 WHERE id=? AND run=? AND answer IS NOT NULL",
                params![q, m.run]
            )? == 1,
            "question not answered"
        );
        tx.commit()?;
        Ok(())
    }

    /// Only invalidate a launch ticket that a supervisor has not yet consumed.
    pub fn reject_launch(&mut self, run: i64, note: &str) -> Result<bool> {
        Ok(self.0.execute(
            "UPDATE runs SET state='stopped',decision=?,ticket=NULL
             WHERE id=? AND state='starting'",
            params![note, run],
        )? == 1)
    }

    /// Preserve a submitted report if the worker exits during or after review.
    pub fn exit(&mut self, run: i64, note: &str) -> Result<bool> {
        Ok(self.0.execute(EXIT, params![note, run])? == 1)
    }

    pub fn ack(&mut self, m: &Worker<'_>, q: i64, key: &str) -> Result<i64> {
        self.write(Some(m), key, json!(["ack", q]), |tx| {
            m.active(tx)?;
            ensure!(
                tx.execute(
                    "UPDATE questions SET acknowledged=1 WHERE id=? AND run=? AND delivered=1",
                    params![q, m.run]
                )? == 1,
                "read the reply with wait before acknowledging it"
            );
            Ok(q)
        })
        .map(|x| x.0)
    }

    pub fn finish(
        &mut self,
        m: &Worker<'_>,
        result: &str,
        evidence: &str,
        key: &str,
    ) -> Result<i64> {
        self.finish_with_preview(m, result, evidence, None, key)
    }

    pub fn finish_with_preview(
        &mut self,
        m: &Worker<'_>,
        result: &str,
        evidence: &str,
        preview: Option<&str>,
        key: &str,
    ) -> Result<i64> {
        let link = preview.map_or(Link::None, Link::Page);
        let report = Report {
            result,
            evidence,
            link,
            ..Report::default()
        };
        self.report(m, &report, key)
    }

    pub fn finish_with_tab(
        &mut self,
        m: &Worker<'_>,
        result: &str,
        evidence: &str,
        url: &str,
        instance: &str,
        key: &str,
    ) -> Result<i64> {
        let report = Report {
            result,
            evidence,
            link: Link::Tab(url, instance),
            ..Report::default()
        };
        self.report(m, &report, key)
    }

    pub fn decide(&mut self, run: i64, accept: bool, note: &str, key: &str) -> Result<i64> {
        required(note)?;
        self.write(None, key, json!(["decide", run, accept, note]), |tx| {
            ensure!(
                !accept || !reports::failed(tx, run)?,
                "R{run} reported that it could not finish, so there is nothing to accept. Stop it with a reason, then start the task again or cancel it"
            );
            // A run that ended by itself is stopped already. The lead's reason settles it.
            if !accept
                && tx.execute(
                    "UPDATE runs SET decision=coalesce(decision||' · ','')||?1
                     WHERE id=?2 AND state='stopped' AND id IN
                       (SELECT run FROM run_stalls WHERE cleared_ms IS NULL)",
                    params![note, run],
                )? == 1
            {
                stalls::settle(tx, run)?;
                return Ok(run);
            }
            let next = if accept { "closed" } else { "stopped" };
            let n = tx.execute(
                "UPDATE runs SET state=?,decision=?,ticket=NULL
                 WHERE id=? AND id IN (SELECT current_run FROM tasks)
                 AND (state='review' OR (?=0 AND state IN ('starting','running')))",
                params![next, note, run, accept],
            )?;
            ensure!(n == 1, "cannot apply decision to this run");
            Ok(run)
        })
        .map(|x| x.0)
    }
}

impl Worker<'_> {
    fn check(&self, db: &Connection) -> Result<()> {
        let valid = db
            .query_row(
                "SELECT 1 FROM runs r JOIN tasks t ON t.current_run=r.id
             WHERE r.id=? AND r.member=? AND r.session=? AND r.state!='stopped'",
                params![self.run, hash(self.token), self.session],
                |_| Ok(()),
            )
            .optional()?;
        if valid.is_none() {
            bail!("invalid or superseded worker binding")
        }
        Ok(())
    }
    fn active(&self, db: &Connection) -> Result<()> {
        ensure!(
            db.query_row(
                "SELECT state='running' FROM runs WHERE id=?",
                [self.run],
                |r| r.get::<_, bool>(0)
            )?,
            "run is no longer active"
        );
        Ok(())
    }
}
