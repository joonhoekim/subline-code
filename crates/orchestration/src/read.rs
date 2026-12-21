use super::{Member, Result, Store};
use anyhow::Context;
use rusqlite::{Connection, Row};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Task {
    pub id: i64,
    pub root: PathBuf,
    pub goal: String,
    pub owner: String,
    pub files: String,
    pub expected: String,
    pub runs: Vec<Run>,
}
#[derive(Debug)]
pub struct Run {
    pub id: i64,
    pub state: String,
    pub session: Option<String>,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub decision: Option<String>,
    pub questions: Vec<Question>,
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
    pub fn task(&self, id: i64) -> Result<Task> {
        let tx = self.0.unchecked_transaction()?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn context(&self, m: &Member<'_>) -> Result<Task> {
        let tx = self.0.unchecked_transaction()?;
        m.check(&tx)?;
        let id = tx.query_row("SELECT task FROM runs WHERE id=?", [m.run], |r| r.get(0))?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(task)
    }
    pub fn list(&self, root: &Path) -> Result<Vec<Task>> {
        let tx = self.0.unchecked_transaction()?;
        let ids = tx
            .prepare("SELECT id FROM tasks WHERE root=? ORDER BY id DESC")?
            .query_map(
                [root.to_str().context("expected UTF-8 worktree path")?],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tasks = ids
            .into_iter()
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
            _ => 6,
        });
        Ok(tasks)
    }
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

fn load(db: &Connection, id: i64) -> Result<Task> {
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
                    runs: vec![],
                })
            },
        )
        .context("unknown task")?;
    task.runs = db.prepare_cached(
        "SELECT id,state,session,result,evidence,decision FROM runs WHERE task=? ORDER BY id DESC"
    )?.query_map([id], |r| Ok(Run {
        id:r.get(0)?, state:r.get(1)?, session:r.get(2)?,
        result:r.get(3)?, evidence:r.get(4)?, decision:r.get(5)?, questions:vec![]
    }))?.collect::<rusqlite::Result<_>>()?;
    let mut questions = db.prepare_cached(
        "SELECT id,body,answer,delivered,acknowledged FROM questions WHERE run=? ORDER BY id",
    )?;
    for run in &mut task.runs {
        run.questions = questions
            .query_map([run.id], question)?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(task)
}
