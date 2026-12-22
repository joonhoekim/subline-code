//! Which process runs an assignment, who leads it, and what every run is at.
use super::{Result, Store};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::path::PathBuf;

/// A session and the process it started with. A session number can be reused
/// after the daemon restarts, a process identity cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The daemon's socket path, as the bytes of the path.
    pub daemon: Vec<u8>,
    pub session: u64,
    pub process: String,
}

/// Which runs to list.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Runs started by this lead and everything delegated below them.
    pub lead: Option<i64>,
    /// A canonical worktree.
    pub root: Option<PathBuf>,
    pub objective: Option<i64>,
}

/// A run of a task, with what the store knows about its progress.
#[derive(Clone, Debug)]
pub struct Assigned {
    pub task: i64,
    pub run: i64,
    pub root: PathBuf,
    pub goal: String,
    pub owner: String,
    pub state: String,
    pub decision: Option<String>,
    pub session: Option<String>,
    /// Missing for a run whose supervisor did not record it.
    pub place: Option<Place>,
    /// The file name of the worker program.
    pub program: Option<String>,
    pub parent_run: Option<i64>,
    pub started_ms: Option<i64>,
    /// The newest event that the run itself caused.
    pub last_event: Option<(String, Option<i64>)>,
    /// The oldest question without an answer.
    pub question: Option<(i64, String)>,
    /// A reply the worker has not read or acknowledged.
    pub unconfirmed_reply: Option<i64>,
    /// Instructions the worker has not read, and when the oldest was sent.
    pub unread: u32,
    pub unread_since_ms: Option<i64>,
    /// The kind and reason of a stall that is still open.
    pub stall: Option<(String, String)>,
    /// The oldest permission its agent waits for, and what it is about.
    pub approval: Option<(i64, String)>,
    /// Delegated tasks that still run or await review.
    pub open_children: u32,
    /// The last line of progress, and when it came.
    pub progress: Option<(String, i64)>,
    /// The report says that the work could not be finished.
    pub failed: bool,
    /// When the usage limit of an open stall resets.
    pub resets_ms: Option<i64>,
}

impl Store {
    /// Remember which process answers for a run. Called by its supervisor.
    pub fn runs_in(&mut self, run: i64, place: &Place, program: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO run_processes(run,daemon,process,program) VALUES(?,?,?,?)",
            params![run, place.daemon, place.process, program],
        )?;
        Ok(())
    }

    /// Where a run's supervisor works, None from before that was recorded.
    pub fn place_of(&self, run: i64) -> Result<Option<Place>> {
        let place = self.0.query_row(
            "SELECT p.daemon,r.session,p.process FROM run_processes p JOIN runs r ON r.id=p.run
             WHERE r.id=? AND r.session IS NOT NULL",
            [run],
            |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?)),
        );
        Ok(place.optional()?.and_then(|(daemon, session, process)| {
            Some(Place {
                daemon,
                session: session.parse().ok()?,
                process,
            })
        }))
    }

    /// The run whose supervisor is this process.
    pub fn run_at(&self, place: &Place) -> Result<Option<i64>> {
        // A reader may come before the first writer of this version.
        if !self.0.table_exists(None, "run_processes")? {
            return Ok(None);
        }
        Ok(self
            .0
            .query_row(
                "SELECT max(p.run) FROM run_processes p JOIN runs r ON r.id=p.run
                 WHERE p.daemon=? AND r.session=? AND p.process=?",
                params![place.daemon, place.session.to_string(), place.process],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn find_lead(&self, place: &Place) -> Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT id FROM leads WHERE daemon=? AND session=? AND process=?",
                params![place.daemon, place.session as i64, place.process],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn lead(&mut self, place: &Place) -> Result<i64> {
        self.0.execute(
            "INSERT OR IGNORE INTO leads(daemon,session,process) VALUES(?,?,?)",
            params![place.daemon, place.session as i64, place.process],
        )?;
        Ok(self.find_lead(place)?.expect("the lead was just recorded"))
    }

    /// The tree of `run` belongs to `lead` from now on.
    pub fn set_lead(&mut self, run: i64, lead: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_leads l JOIN run_roots r ON r.root=l.root_run
                           WHERE r.run=?1 AND l.lead=?2)",
            params![run, lead],
            |row| row.get(0),
        )?;
        if !known {
            // The new tree may hold events from before the last line this lead got,
            // so that position moves back and the events it covered are marked.
            tx.execute(
                "UPDATE task_events SET seen=1
                 WHERE seq<=(SELECT woken_seq FROM leads WHERE id=?1)
                   AND run IN (SELECT rr.run FROM run_roots rr
                               JOIN run_leads l ON l.root_run=rr.root WHERE l.lead=?1)",
                [lead],
            )?;
            tx.execute("UPDATE leads SET woken_seq=0 WHERE id=?", [lead])?;
            // What an earlier lead read is news to this one.
            tx.execute(
                "UPDATE task_events SET seen=0 WHERE run IN (SELECT run FROM run_roots
                   WHERE root=(SELECT root FROM run_roots WHERE run=?1))",
                [run],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO run_leads(root_run,lead)
                 SELECT root,?2 FROM run_roots WHERE run=?1",
                params![run, lead],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The current run of every task in scope, the oldest first.
    pub fn assigned(&self, scope: &Scope) -> Result<Vec<Assigned>> {
        self.select(scope, None)
    }

    /// A run and every attempt at the tasks delegated below it, in any state.
    pub fn tree(&self, run: i64) -> Result<Vec<Assigned>> {
        self.select(&Scope::default(), Some(run))
    }

    fn select(&self, scope: &Scope, tree: Option<i64>) -> Result<Vec<Assigned>> {
        let root = scope
            .root
            .as_deref()
            .map(|path| super::utf8(path))
            .transpose()?;
        let mut stmt = self.0.prepare_cached(
            "SELECT t.id,r.id,t.root,t.goal,t.owner,r.state,r.decision,r.session,
                p.daemon,p.process,p.program,d.parent_run,
                (SELECT at_ms FROM task_events WHERE run=r.id AND kind='start'),
                e.kind,e.at_ms,q.id,q.body,
                (SELECT min(id) FROM questions
                 WHERE run=r.id AND answer IS NOT NULL AND acknowledged=0),
                (SELECT count(*) FROM delegations c JOIN tasks ct ON ct.id=c.task
                 JOIN runs cr ON cr.id=ct.current_run
                 WHERE c.parent_run=r.id AND cr.state IN ('starting','running','review')),
                s.kind,s.reason,
                (SELECT count(*) FROM run_messages WHERE run=r.id AND read_ms IS NULL),
                (SELECT min(sent_ms) FROM run_messages WHERE run=r.id AND read_ms IS NULL),
                a.id,a.summary,g.body,g.at_ms,
                coalesce((SELECT failed FROM run_reports WHERE run=r.id),0),s.resets_ms
             FROM runs r JOIN tasks t ON t.id=r.task
             JOIN run_roots rr ON rr.run=r.id
             LEFT JOIN run_leads l ON l.root_run=rr.root
             LEFT JOIN run_processes p ON p.run=r.id
             LEFT JOIN delegations d ON d.task=t.id
             LEFT JOIN task_events e ON e.seq=(
                SELECT max(seq) FROM task_events WHERE run=r.id AND kind IN
                  ('start','register','ask','delivery','ack','read','review'))
             LEFT JOIN questions q ON q.id=(SELECT min(id) FROM questions
                                            WHERE run=r.id AND answer IS NULL)
             LEFT JOIN run_stalls s ON s.run=r.id AND s.cleared_ms IS NULL
             LEFT JOIN run_approvals a ON a.id=(SELECT min(id) FROM run_approvals
                                                WHERE run=r.id AND over_ms IS NULL)
             LEFT JOIN run_progress g ON g.id=(SELECT max(id) FROM run_progress WHERE run=r.id)
             WHERE (?1 IS NULL OR l.lead=?1) AND (?2 IS NULL OR t.root=?2)
               AND (?4 IS NULL OR t.id IN (SELECT task FROM task_objectives WHERE objective=?4))
               AND CASE WHEN ?3 IS NULL THEN r.id=t.current_run
                 AND NOT EXISTS (SELECT 1 FROM cancelled_tasks WHERE task=t.id) ELSE r.id IN (
                 WITH RECURSIVE below(run) AS (
                   SELECT ?3
                   UNION
                   SELECT cr.id FROM below JOIN delegations c ON c.parent_run=below.run
                   JOIN runs cr ON cr.task=c.task
                 )
                 SELECT run FROM below) END
             ORDER BY r.id",
        )?;
        let rows = stmt.query_map(params![scope.lead, root, tree, scope.objective], |r| {
            let session: Option<String> = r.get(7)?;
            let place = match (
                r.get::<_, Option<Vec<u8>>>(8)?,
                session.as_ref().and_then(|s| s.parse().ok()),
                r.get(9)?,
            ) {
                (Some(daemon), Some(session), Some(process)) => Some(Place {
                    daemon,
                    session,
                    process,
                }),
                _ => None,
            };
            let kind: Option<String> = r.get(13)?;
            let at = r.get(14)?;
            let question: Option<i64> = r.get(15)?;
            let stall: Option<String> = r.get(19)?;
            Ok(Assigned {
                task: r.get(0)?,
                run: r.get(1)?,
                root: PathBuf::from(r.get::<_, String>(2)?),
                goal: r.get(3)?,
                owner: r.get(4)?,
                state: r.get(5)?,
                decision: r.get(6)?,
                session,
                place,
                program: r.get(10)?,
                parent_run: r.get(11)?,
                started_ms: r.get(12)?,
                last_event: kind.map(|kind| (kind, at)),
                question: question
                    .map(|id| r.get(16).map(|body| (id, body)))
                    .transpose()?,
                unconfirmed_reply: r.get(17)?,
                open_children: r.get(18)?,
                unread: r.get(21)?,
                unread_since_ms: r.get(22)?,
                approval: r
                    .get::<_, Option<i64>>(23)?
                    .map(|id| r.get(24).map(|text| (id, text)))
                    .transpose()?,
                progress: r
                    .get::<_, Option<String>>(25)?
                    .map(|body| r.get(26).map(|at| (body, at)))
                    .transpose()?,
                failed: r.get(27)?,
                resets_ms: r.get(28)?,
                stall: stall
                    .map(|kind| r.get(20).map(|reason| (kind, reason)))
                    .transpose()?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
