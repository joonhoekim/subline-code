use super::{
    Approval, Cancelled, Dependency, Message, Notice, Outcome, Progress, Result, Scope, Stall,
    Store, Worker, approvals, changes, dependencies, messages, notices, objectives, reports,
    stalls,
};
use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxItem {
    pub task: i64,
    pub run: i64,
    pub root: PathBuf,
    pub goal: String,
    pub owner: String,
    pub kind: InboxKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxKind {
    Question {
        id: i64,
        body: String,
    },
    Review {
        result: String,
        evidence: String,
        preview: Option<String>,
        tab: Option<String>,
        outcome: Outcome,
    },
    Undelivered {
        id: i64,
        body: String,
        answer: String,
        delivered: bool,
    },
    /// An instruction the worker has not read for a while.
    Unread(Message),
    /// Its agent waits for a permission.
    Approval(Approval),
    /// Something the worker told without needing an answer.
    Notice(Notice),
    /// No progress, and nothing of the above says why.
    Stalled(Stall),
}

#[derive(Debug)]
pub struct Task {
    pub id: i64,
    pub root: PathBuf,
    pub goal: String,
    pub owner: String,
    pub files: String,
    pub expected: String,
    pub dependencies: Vec<Dependency>,
    pub follow_up: Option<i64>,
    pub parent_run: Option<i64>,
    pub objective: Option<i64>,
    pub cancelled: Option<Cancelled>,
    pub runs: Vec<Run>,
}
#[derive(Debug)]
pub struct Run {
    pub id: i64,
    /// Distinguishes registrations even when a database is recreated with the same run IDs.
    pub observation_key: Option<String>,
    pub state: String,
    pub session: Option<String>,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub preview: Option<String>,
    pub tab: Option<String>,
    pub decision: Option<String>,
    pub outcome: Outcome,
    /// What the worker said on the way, the oldest first.
    pub progress: Vec<Progress>,
    pub questions: Vec<Question>,
    pub messages: Vec<Message>,
    /// The latest stall, open or not.
    pub stall: Option<Stall>,
    pub children: Vec<i64>,
}
#[derive(Debug)]
pub struct Question {
    pub id: i64,
    pub body: String,
    pub answer: Option<String>,
    pub delivered: bool,
    pub acknowledged: bool,
}
impl Task {
    pub fn state(&self) -> &str {
        if self.cancelled.is_some() {
            return "cancelled";
        }
        if self.runs.first().is_none_or(|run| run.state == "stopped")
            && self.dependencies.iter().any(|d| d.state != "closed")
        {
            return "blocked";
        }
        let Some(run) = self.runs.first() else {
            return "pending";
        };
        if run.state == "running" {
            if run.questions.iter().any(|q| q.answer.is_none()) {
                return "waiting";
            }
            if run.questions.iter().any(|q| !q.acknowledged) {
                return "answered";
            }
        }
        &run.state
    }
}

impl Store {
    /// Read current requests across all tasks or just the supplied canonical worktrees.
    pub fn inbox(&self, roots: Option<&[PathBuf]>) -> Result<Vec<InboxItem>> {
        if let Some([]) = roots {
            return Ok(Vec::new());
        }
        let roots = roots.map(serde_json::to_string).transpose()?;
        // Keep the schema check and inbox rows in the same snapshot during upgrades.
        let tx = self.0.unchecked_transaction()?;
        let preview = preview_column(&tx)?;
        let mut stmt = tx.prepare_cached(&format!(
            "SELECT t.id, r.id, t.root, t.goal, t.owner, r.state, r.result, r.evidence,
                    q.id, q.body, q.answer, q.delivered, {preview}
             FROM tasks t JOIN runs r ON r.id=t.current_run
             LEFT JOIN questions q ON q.run=r.id AND r.state IN ('running','stopped')
             WHERE (?1 IS NULL OR t.root IN (SELECT value FROM json_each(?1)))
               AND (r.state='review'
                    OR (r.state='running' AND q.id IS NOT NULL AND q.answer IS NULL)
                    OR (r.state='stopped' AND q.answer IS NOT NULL AND q.acknowledged=0))
             ORDER BY CASE r.state WHEN 'running' THEN 0 WHEN 'review' THEN 1 ELSE 2 END,
                      coalesce(q.id, r.id)"
        ))?;
        let mut rows = stmt.query([&roots])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let kind = match row.get::<_, String>(5)?.as_str() {
                "running" => InboxKind::Question {
                    id: row.get(8)?,
                    body: row.get(9)?,
                },
                "review" => InboxKind::Review {
                    result: row.get(6)?,
                    evidence: row.get(7)?,
                    preview: row.get(12)?,
                    tab: row.get(13)?,
                    outcome: reports::outcome(&tx, row.get(1)?)?,
                },
                "stopped" => InboxKind::Undelivered {
                    id: row.get(8)?,
                    body: row.get(9)?,
                    answer: row.get(10)?,
                    delivered: row.get(11)?,
                },
                state => anyhow::bail!("unexpected inbox state {state}"),
            };
            items.push(InboxItem {
                task: row.get(0)?,
                run: row.get(1)?,
                root: PathBuf::from(row.get::<_, String>(2)?),
                goal: row.get(3)?,
                owner: row.get(4)?,
                kind,
            });
        }
        drop(rows);
        drop(stmt);
        if tx.table_exists(None, "run_stalls")? {
            // After the questions, before the reviews: a stalled worker holds up others.
            let at = items
                .iter()
                .position(|i| !matches!(i.kind, InboxKind::Question { .. }))
                .unwrap_or(items.len());
            items.splice(at..at, stalled(&tx, roots.as_deref())?);
            items.extend(overdue(&tx, roots.as_deref())?);
        }
        if tx.table_exists(None, "run_approvals")? {
            // Beside the questions: both hold a worker until they are answered.
            let at = items
                .iter()
                .position(|i| !matches!(i.kind, InboxKind::Question { .. }))
                .unwrap_or(items.len());
            items.splice(at..at, approvals::open(&tx, roots.as_deref())?);
        }
        if tx.table_exists(None, "run_notices")? {
            items.extend(notices::unread(&tx, roots.as_deref())?);
        }
        let mut problem = None;
        items.retain(|item| match changes::cancelled(&tx, item.task) {
            Ok(cancelled) => cancelled.is_none(),
            Err(e) => {
                problem = Some(e);
                true
            }
        });
        problem.map_or(Ok(items), Err)
    }

    /// The inbox for one worktree, one objective or all.
    pub fn inbox_in(&self, scope: &Scope) -> Result<Vec<InboxItem>> {
        let mut items = self.inbox(scope.root.as_ref().map(std::slice::from_ref))?;
        if let Some(objective) = scope.objective {
            let tasks = self.tasks_of(objective)?;
            items.retain(|item| tasks.contains(&item.task));
        }
        Ok(items)
    }

    pub fn task(&self, id: i64) -> Result<Task> {
        let tx = self.0.unchecked_transaction()?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn task_for_run(&self, run: i64) -> Result<Task> {
        let tx = self.0.unchecked_transaction()?;
        let task = load_for_run(&tx, run)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn context(&self, m: &Worker<'_>) -> Result<Task> {
        let tx = self.0.unchecked_transaction()?;
        m.check(&tx)?;
        let task = load_for_run(&tx, m.run)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn list(&self, root: &Path) -> Result<Vec<Task>> {
        self.tasks(&Scope {
            root: Some(root.to_owned()),
            ..Scope::default()
        })
    }

    /// The tasks of a worktree or an objective, those that need the lead first.
    pub fn tasks(&self, scope: &Scope) -> Result<Vec<Task>> {
        let root = scope.root.as_deref().map(super::utf8).transpose()?;
        let within = scope.objective.map(|o| self.tasks_of(o)).transpose()?;
        let tx = self.0.unchecked_transaction()?;
        let ids = tx
            .prepare("SELECT id FROM tasks WHERE ?1 IS NULL OR root=?1 ORDER BY id DESC")?
            .query_map([root], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tasks = ids
            .into_iter()
            .filter(|id| within.as_ref().is_none_or(|tasks| tasks.contains(id)))
            .map(|id| load(&tx, id))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        tasks.sort_by_key(|t| match t.state() {
            "waiting" => 0,
            "answered" => 1,
            "review" => 2,
            "starting" => 3,
            "running" => 4,
            "pending" => 5,
            "cancelled" => 7,
            _ => 6,
        });
        Ok(tasks)
    }
}

fn stalled(db: &Connection, roots: Option<&str>) -> Result<Vec<InboxItem>> {
    let columns = stalls::columns(db)?;
    let mut stmt = db.prepare_cached(&format!(
        "SELECT t.id,r.id,t.root,t.goal,t.owner,{columns}
         FROM run_stalls s JOIN runs r ON r.id=s.run JOIN tasks t ON t.current_run=r.id
         WHERE s.cleared_ms IS NULL
           AND (?1 IS NULL OR t.root IN (SELECT value FROM json_each(?1)))
         ORDER BY s.id"
    ))?;
    let rows = stmt.query_map([roots], |r| {
        Ok(InboxItem {
            task: r.get(0)?,
            run: r.get(1)?,
            root: PathBuf::from(r.get::<_, String>(2)?),
            goal: r.get(3)?,
            owner: r.get(4)?,
            kind: InboxKind::Stalled(Stall::read(r, 5)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn overdue(db: &Connection, roots: Option<&str>) -> Result<Vec<InboxItem>> {
    let mut stmt = db.prepare_cached(
        "SELECT t.id,r.id,t.root,t.goal,t.owner,m.id,m.body,m.sent_ms,m.typed_ms IS NOT NULL
         FROM run_messages m JOIN runs r ON r.id=m.run JOIN tasks t ON t.current_run=r.id
         WHERE m.overdue=1 AND m.read_ms IS NULL AND r.state IN ('starting','running')
           AND (?1 IS NULL OR t.root IN (SELECT value FROM json_each(?1)))
         ORDER BY m.id",
    )?;
    let rows = stmt.query_map([roots], |r| {
        Ok(InboxItem {
            task: r.get(0)?,
            run: r.get(1)?,
            root: PathBuf::from(r.get::<_, String>(2)?),
            goal: r.get(3)?,
            owner: r.get(4)?,
            kind: InboxKind::Unread(Message {
                id: r.get(5)?,
                body: r.get(6)?,
                sent_ms: r.get(7)?,
                typed: r.get(8)?,
                read: false,
            }),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// A reader can see a version 1 database before the first upgraded writer opens it.
fn preview_column(db: &Connection) -> Result<&'static str> {
    Ok(if db.table_exists(None, "run_tabs")? {
        "coalesce((SELECT url FROM run_tabs WHERE run=r.id),
                  (SELECT url FROM run_previews WHERE run=r.id)),
         (SELECT instance FROM run_tabs WHERE run=r.id)"
    } else if db.table_exists(None, "run_previews")? {
        "(SELECT url FROM run_previews WHERE run=r.id),NULL"
    } else {
        "NULL,NULL"
    })
}

fn question(row: &Row<'_>) -> rusqlite::Result<Question> {
    Ok(Question {
        id: row.get(0)?,
        body: row.get(1)?,
        answer: row.get(2)?,
        delivered: row.get(3)?,
        acknowledged: row.get(4)?,
    })
}

fn load_for_run(db: &Connection, run: i64) -> Result<Task> {
    let id = db
        .query_row("SELECT task FROM runs WHERE id=?", [run], |r| r.get(0))
        .optional()?
        .with_context(|| format!("unknown run R{run}"))?;
    load(db, id)
}

pub(super) fn load(db: &Connection, id: i64) -> Result<Task> {
    let mut task = db
        .query_row(
            "SELECT root,goal,owner,files,expected FROM tasks WHERE id=?",
            [id],
            |r| {
                Ok(Task {
                    id,
                    root: PathBuf::from(r.get::<_, String>(0)?),
                    goal: r.get(1)?,
                    owner: r.get(2)?,
                    files: r.get(3)?,
                    expected: r.get(4)?,
                    dependencies: vec![],
                    follow_up: None,
                    parent_run: None,
                    objective: None,
                    cancelled: None,
                    runs: vec![],
                })
            },
        )
        .optional()?
        .with_context(|| format!("unknown task T{id}"))?;
    dependencies::load(db, &mut task)?;
    task.objective = objectives::of_task(db, id)?;
    task.cancelled = changes::cancelled(db, id)?;
    let preview = preview_column(db)?;
    task.runs = db
        .prepare_cached(&format!(
            "SELECT id,state,session,result,evidence,decision,{preview},member
             FROM runs r WHERE task=? ORDER BY id DESC"
        ))?
        .query_map([id], |r| {
            Ok(Run {
                id: r.get(0)?,
                state: r.get(1)?,
                session: r.get(2)?,
                result: r.get(3)?,
                evidence: r.get(4)?,
                decision: r.get(5)?,
                preview: r.get(6)?,
                tab: r.get(7)?,
                observation_key: r
                    .get::<_, Option<String>>(8)?
                    .map(|worker| super::hash(&format!("process:{worker}"))),
                outcome: Outcome::default(),
                progress: vec![],
                questions: vec![],
                messages: vec![],
                stall: None,
                children: vec![],
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if db.table_exists(None, "delegations")? {
        task.parent_run = db.query_row(
            "SELECT (SELECT parent_run FROM delegations WHERE task=?)",
            [id],
            |r| r.get(0),
        )?;
        let mut children =
            db.prepare_cached("SELECT task FROM delegations WHERE parent_run=? ORDER BY task")?;
        for run in &mut task.runs {
            run.children = children
                .query_map([run.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
    }
    if db.table_exists(None, "run_stalls")? {
        let columns = stalls::columns(db)?;
        let mut stalls = db.prepare_cached(&format!(
            "SELECT {columns} FROM run_stalls s WHERE run=? ORDER BY id DESC LIMIT 1"
        ))?;
        for run in &mut task.runs {
            run.messages = messages::of_run(db, run.id)?;
            run.stall = stalls
                .query_row([run.id], |r| Stall::read(r, 0))
                .optional()?;
        }
    }
    let mut questions = db.prepare_cached(
        "SELECT id,body,answer,delivered,acknowledged FROM questions WHERE run=? ORDER BY id",
    )?;
    for run in &mut task.runs {
        run.outcome = reports::outcome(db, run.id)?;
        run.progress = reports::progress(db, run.id)?;
        run.questions = questions
            .query_map([run.id], question)?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(task)
}
