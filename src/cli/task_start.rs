//! `slc task start`.
use super::{
    agent::may_skip,
    worktree::add::{self, Answers},
};
use crate::{
    add::Request,
    agents::{
        catalog,
        options::{self, Launch, NEVER},
    },
    launch,
    project_settings::Stores,
    sessions::clean,
    tasks::{Options, SETUP, dispatch, place, wake},
};
use anyhow::{Error, Result, anyhow, ensure};
use std::path::{Path, PathBuf};
use subline_core::{Start, Store};

/// A new worktree for the task, with the setup command its worker runs first.
struct Place {
    root: PathBuf,
    setup: Option<String>,
}

/// What the command line says about a new worktree.
struct Wanted {
    branch: String,
    base: Option<String>,
    answers: Answers,
}

fn wanted(options: &mut Options) -> Result<Option<Wanted>> {
    let branch = options.take("--worktree")?;
    let base = options.take("--base")?;
    let no_setup = options.flag("--no-setup");
    let copy = match (options.flag("--copy-all"), options.flag("--no-copy")) {
        (true, true) => anyhow::bail!("choose --copy-all or --no-copy"),
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    };
    let Some(branch) = branch else {
        ensure!(
            base.is_none() && !no_setup && copy.is_none(),
            "--base, --no-setup, --copy-all and --no-copy go with --worktree BRANCH"
        );
        return Ok(None);
    };
    let answers = Answers {
        no_setup,
        copy,
        ..Answers::default()
    };
    Ok(Some(Wanted {
        branch,
        base,
        answers,
    }))
}

/// Create it from the checkout that the task names.
fn create(task: i64, from: &Path, wanted: Wanted) -> Result<Place> {
    let mut request = Request::new(super::worktree::checkout(from)?, Stores::user());
    request.branch = wanted.branch.as_str().into();
    if let Some(base) = &wanted.base {
        request.base = base.as_str().into();
    }
    request.hold_setup = true;
    let created = add::create(request, wanted.answers)?;
    let root = created.path.display();
    for note in &created.notes {
        eprintln!("slc: {}", clean(note));
    }
    if let Some(failure) = created.failure {
        return Err(anyhow!(
            "{}. The worktree {root} was created and T{task} was not started. To go on in it use slc task update T{task} --repo {root}",
            clean(&failure)
        ));
    }
    eprintln!("slc: Created {root}");
    Ok(Place {
        root: created.path,
        setup: created.held_setup,
    })
}

/// The agent and what its command line leaves to the defaults of the user and the
/// project. The files of a repository cannot choose a permission mode.
fn agent(name: &str, chosen: options::Options, project: &Path) -> Result<Launch> {
    let failed = |e: String| anyhow!(clean(&e));
    let agent = catalog::find(name).map_err(failed)?;
    ensure!(agent.installed(), clean(&agent.missing()));
    let settings = Stores::user().load(project);
    settings.readable().map_err(failed)?;
    let below = settings.agent(&agent.id);
    let options = chosen.clone().over(&below);
    let launch = options.launch(&agent, "{brief}").map_err(failed)?;
    may_skip(&agent, &chosen, &below)?;
    if options.skips(&agent) {
        eprintln!("{} {NEVER}", clean(&agent.name));
    }
    Ok(launch)
}

/// `--model`, `--effort` and `--permissions` of this start.
fn chosen(options: &mut Options) -> Result<options::Options> {
    let mut chosen = options::Options::default();
    for name in ["model", "effort", "permissions"] {
        if let Some(value) = options.take(&format!("--{name}"))? {
            chosen.set(name, Some(vec![value])).map_err(Error::msg)?;
        }
    }
    Ok(chosen)
}

pub(super) fn run(
    db: &mut Store,
    dir: &Path,
    task: i64,
    mut options: Options,
    command: &[String],
    key: &str,
) -> Result<()> {
    let max_workers = options
        .take("--max-workers")?
        .map(|n| n.parse())
        .transpose()?;
    let notify = options.flag("--notify");
    let name = options.take("--agent")?;
    let chosen = chosen(&mut options)?;
    let wanted = wanted(&mut options)?;
    options.done()?;
    ensure!(
        name.is_some() || chosen.is_empty(),
        "--model, --effort and --permissions go with --agent NAME"
    );
    let from = db.task(task)?.root;
    let mut worker = match (&name, command) {
        (Some(_), [_, ..]) => anyhow::bail!("choose --agent NAME or -- PROGRAM"),
        (Some(name), []) => agent(name, chosen, &launch::project(&from))?,
        (None, []) => anyhow::bail!(
            "name the worker: --agent NAME or -- PROGRAM [ARG ...]. Agents: {}",
            catalog::names()
        ),
        (None, words) => Launch {
            command: words.to_vec(),
            vars: vec![],
        },
    };
    let branch = wanted.as_ref().map(|w| w.branch.clone());
    let mut start = Start {
        task,
        command: &worker.command,
        max_workers,
        branch: branch.as_deref(),
        root: None,
    };
    let mut place = None;
    // A repeated request must not create a second worktree, and a task that
    // cannot start must not leave one behind.
    if let Some(wanted) = wanted
        && db.can_start(&start, key)?
    {
        place = Some(create(task, &from, wanted)?);
    }
    start.root = place.as_ref().map(|p| p.root.as_path());
    // Creating it takes a while, in which the task can be cancelled or started.
    let claim = db.start(&start, key).map_err(|e| match &place {
        Some(place) => e.context(format!(
            "The worktree {} was created, and T{task} was not started in it",
            place.root.display()
        )),
        None => e,
    })?;
    if claim.ticket.is_some() {
        place::lead(db, claim.id)?;
        if notify {
            db.allow_notify(claim.id, true)?;
        }
    }
    let root = db.task(task)?.root;
    if let Some(setup) = place.and_then(|p| p.setup) {
        worker.command.splice(0..0, [SETUP.to_owned(), setup]);
    }
    dispatch(db, dir, &root, task, &claim, &worker, None)?;
    wake::kick(db, dir, claim.id);
    println!("R{}", claim.id);
    Ok(())
}
