//! What there is to do: new tasks, changes before a start, objectives, the list.
use super::{Options, dependencies, id, json, observe, short, worktree};
use crate::sessions::clean;
use anyhow::{Context, Result, bail, ensure};
use std::path::PathBuf;
use subline_core::{Assignment, Change, Scope, Store, Task};

/// The IDs of tasks, as `T1,T2`.
fn tasks(ids: &str) -> Result<Vec<i64>> {
    ids.split(',').map(|s| id(s.trim(), 'T')).collect()
}

/// `--repo` and `--objective`. Without either, `scope` has no limit.
pub(crate) fn scope(db: &Store, options: &mut Options) -> Result<Scope> {
    let root = options.take("--repo")?;
    let objective = options.take("--objective")?;
    let objective = objective.map(|s| id(&s, 'O')).transpose()?;
    if let Some(objective) = objective {
        // An unknown one would look like an empty one.
        db.tasks_of(objective)?;
    }
    Ok(Scope {
        lead: None,
        root: root.as_deref().map(worktree).transpose()?,
        objective,
    })
}

/// A new task. `follow_up` is the accepted run it goes on from.
pub(crate) fn create(
    db: &mut Store,
    goal: &str,
    follow_up: Option<i64>,
    mut options: Options,
    key: &str,
) -> Result<()> {
    let (root, owner, files, expected) = match follow_up {
        Some(run) => {
            let parent = db.task_for_run(run)?;
            (parent.root, parent.owner, parent.files, parent.expected)
        }
        None => (
            options.checkout()?,
            "worker".into(),
            "Only files required by the goal".into(),
            "Changed files and verification results".into(),
        ),
    };
    let after = options.take("--after")?;
    let after = after.as_deref().map(tasks).transpose()?.unwrap_or_default();
    let objective = options.take("--objective")?;
    let objective = objective.map(|s| id(&s, 'O')).transpose()?;
    let owner = options.take("--owner")?.unwrap_or(owner);
    let files = options.take("--files")?.unwrap_or(files);
    let expected = options.take("--expect")?.unwrap_or(expected);
    options.done()?;
    let assignment = Assignment {
        root: &root,
        goal,
        owner: &owner,
        files: &files,
        expected: &expected,
    };
    let task = db.create_in(assignment, &after, follow_up, objective, key)?;
    println!("T{task}");
    Ok(())
}

/// `slc task update T1 ...`.
pub(crate) fn update(
    db: &mut Store,
    task: i64,
    goal: Option<String>,
    mut options: Options,
    key: &str,
) -> Result<()> {
    let none = |s: &String| s == "none";
    let owner = options.take("--owner")?;
    let files = options.take("--files")?;
    let expected = options.take("--expect")?;
    let after = options.take("--after")?;
    let after = match after {
        Some(s) if none(&s) => Some(vec![]),
        after => after.as_deref().map(tasks).transpose()?,
    };
    let objective = match options.take("--objective")? {
        Some(s) if none(&s) => Some(None),
        objective => objective.map(|s| id(&s, 'O')).transpose()?.map(Some),
    };
    let root: Option<PathBuf> = options
        .take("--repo")?
        .as_deref()
        .map(worktree)
        .transpose()?;
    options.done()?;
    let change = Change {
        goal: goal.as_deref(),
        owner: owner.as_deref(),
        files: files.as_deref(),
        expected: expected.as_deref(),
        after: after.as_deref(),
        objective,
        root: root.as_deref(),
    };
    ensure!(
        goal.is_some()
            || owner.is_some()
            || files.is_some()
            || expected.is_some()
            || after.is_some()
            || objective.is_some()
            || root.is_some(),
        "name what changes: --goal, --file, --owner, --files, --expect, --after, --objective or --repo"
    );
    println!("T{}", db.update(task, change, key)?);
    Ok(())
}

/// `slc task objective new TITLE` and `slc task objective list`.
pub(crate) fn objective(db: &mut Store, word: &str, mut options: Options, key: &str) -> Result<()> {
    match word {
        "new" => {
            ensure!(!options.0.is_empty(), "name the objective");
            let title = options.0.remove(0);
            options.done()?;
            println!("O{}", db.new_objective(&title, key)?);
        }
        "list" => {
            let finished = options.flag("--finished");
            let as_json = options.flag("--json");
            options.done()?;
            let mut all = db.objectives()?;
            all.retain(|o| finished || o.open());
            if as_json {
                println!("{}", json::objectives(&all));
                return Ok(());
            }
            for o in all {
                let states: Vec<_> = o.tasks.iter().map(|(s, n)| format!("{n} {s}")).collect();
                let states = match states.is_empty() {
                    true => "no tasks".into(),
                    false => states.join(" · "),
                };
                println!("O{}  {}  {states}", o.id, short(&o.title, 100));
            }
        }
        _ => bail!("expected new or list"),
    }
    Ok(())
}

/// `slc task list`.
pub(crate) fn list(db: &Store, mut options: Options) -> Result<()> {
    let ready = options.flag("--ready");
    let as_json = options.flag("--json");
    let mut scope = scope(db, &mut options)?;
    options.done()?;
    // An objective can span worktrees.
    if scope.root.is_none() && scope.objective.is_none() {
        scope.root = Some(worktree(".")?);
    }
    let mut tasks = db.tasks(&scope)?;
    tasks.retain(|t| t.state() != "cancelled" && (!ready || t.state() == "pending"));
    if as_json {
        println!("{}", json::tasks(&tasks));
        return Ok(());
    }
    for t in &tasks {
        println!("{}", line(t));
    }
    if tasks.is_empty() {
        // Not on standard output, which a script may count.
        eprintln!("{}", nothing(ready, &scope));
    }
    Ok(())
}

/// A list looks at one worktree unless told otherwise, which is easy to forget.
fn nothing(ready: bool, scope: &Scope) -> String {
    let what = if ready {
        "No task is ready"
    } else {
        "No tasks"
    };
    match scope.objective {
        Some(id) => format!("{what} in O{id}"),
        None => format!("{what} in this worktree. --repo DIR lists those of another"),
    }
}

fn line(t: &Task) -> String {
    let run = t.runs.first();
    let mut line = format!("T{}  {}", t.id, t.state());
    if t.state() == "review" && run.is_some_and(|r| r.outcome.failed) {
        line += " (failed)";
    }
    line += &format!("  {}", short(&t.goal, 100));
    if t.state() == "blocked" {
        line += &format!("  [{}]", dependencies(t));
    }
    let open = |r: &&subline_core::Run| r.state == "running";
    if let Some(last) = run.filter(open).and_then(|r| r.progress.last()) {
        line += &format!("  [{}]", said(&last.body, last.at_ms));
    }
    line
}

/// A line of progress with its age.
pub(crate) fn said(body: &str, at_ms: i64) -> String {
    let ago = observe::now_ms().saturating_sub(at_ms.max(0) as u64);
    format!("{}, {} ago", clean(body), observe::age(ago))
}

/// The kinds of `--kinds ask,review`.
pub(crate) fn kinds(list: &str) -> Result<Vec<String>> {
    use subline_core::events::KINDS;
    let one = |kind: &str| {
        let kind = kind.trim();
        let known = KINDS.iter().find(|k| **k == kind);
        known.map(|k| k.to_string()).with_context(|| {
            format!(
                "unknown kind of event {kind:?}. Use some of {}",
                KINDS.join(", ")
            )
        })
    };
    list.split(',').map(one).collect()
}
