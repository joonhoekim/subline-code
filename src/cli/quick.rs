//! Quick commands from a command line.
use super::Command;
use crate::{
    quick::{self, Entry, Quick, Run, Source, Values},
    sessions::clean,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    ffi::OsString,
    io::{self, BufRead, IsTerminal},
    path::Path,
};

pub(super) const COMMAND: Command = Command {
    usage: "slc quick list [--json]
slc quick run NAME [FOLDER]
slc quick add NAME [--insert | --send] [--project] TEXT
slc quick remove NAME",
    notes: "quick commands are named texts for the project of the current folder. run opens
one in a session of its own and prints the session number. One that goes into
an open session (--insert, --send) runs from the workbench. A repository offers
its own as [[quick]] tables in .slc.toml, and each asks for approval once.",
    own_help: false,
    claims: |args| {
        let known = ["list", "run", "add", "remove"];
        args[0] == "quick" && args.get(1).is_some_and(|a| known.iter().any(|k| a == k))
    },
    run: |args| run(&args[1..]),
};

fn run(args: &[OsString]) -> Result<()> {
    let words: Vec<_> = args
        .iter()
        .map(|a| a.to_str().context("Use UTF-8 arguments"))
        .collect::<Result<_>>()?;
    match words[..] {
        ["list"] => list(false),
        ["list", "--json"] => list(true),
        ["run", name] => start(name, Path::new(".")),
        ["run", name, folder] => start(name, Path::new(folder)),
        ["add", name, ref rest @ ..] => add(name, rest),
        ["remove", name] => remove(name),
        _ => Err(super::invalid()),
    }
}

fn load(folder: &Path) -> Result<(crate::projects::Tree, Vec<Entry>)> {
    let (active, mut trees) = super::discover(folder)
        .with_context(|| format!("Folder unavailable: {}", folder.display()))?;
    let tree = trees.swap_remove(active);
    let listing = quick::load(&tree.project);
    if let Some(problem) = listing.problem {
        eprintln!("slc: {}", clean(&problem));
    }
    Ok((tree, listing.entries))
}

fn list(json: bool) -> Result<()> {
    let (_, entries) = load(Path::new("."))?;
    if json {
        let rows: Vec<_> = entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "name": e.quick.name,
                    "text": e.quick.text,
                    "run": e.quick.run,
                    "repository": e.source != Source::User,
                    "approved": e.source != Source::Repository { approved: false },
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    for Entry { quick, source } in &entries {
        let note = match source {
            Source::User => "",
            Source::Repository { approved: true } => "  (repository)",
            Source::Repository { approved: false } => "  (repository, not approved)",
        };
        println!("{}  [{}]{note}", clean(&quick.name), quick.run.name());
        for line in quick.text.lines() {
            println!("    {}", clean(line));
        }
    }
    Ok(())
}

fn pick<'a>(entries: &'a [Entry], name: &str) -> Result<&'a Entry> {
    let mut found = entries.iter().filter(|e| e.quick.name == name);
    let entry = found
        .next()
        .ok_or_else(|| anyhow!("No quick command named {name:?}"))?;
    ensure!(
        found.next().is_none(),
        "Several quick commands are named {name:?}. Choose in the workbench"
    );
    Ok(entry)
}

fn start(name: &str, folder: &Path) -> Result<()> {
    let (tree, entries) = load(folder)?;
    let entry = pick(&entries, name)?;
    ensure!(
        entry.quick.run == Run::Tab,
        "{name:?} goes into an open session. Choose it in the workbench"
    );
    let values = Values {
        worktree: tree.root.clone(),
        branch: tree.git.then(|| tree.branch.clone()),
        file: None,
    };
    let text = quick::expand(&entry.quick.text, &values, true).map_err(|e| anyhow!(e))?;
    if entry.source == (Source::Repository { approved: false }) {
        approve(&tree.project, &entry.quick)?;
    }
    let id = quick::start(&tree.project, &tree.root, name, text).map_err(|e| anyhow!(clean(&e)))?;
    println!("#{id}");
    Ok(())
}

/// Only a person at a terminal can agree. A flag would let a program do it.
fn approve(project: &Path, quick: &Quick) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stderr().is_terminal(),
        "{:?} comes from the repository and is not approved. Run it in the workbench or a terminal",
        quick.name
    );
    eprintln!("From the repository, not approved yet:\n");
    for line in quick.text.lines() {
        eprintln!("    {}", clean(line));
    }
    eprint!("\nRun it now and whenever the text is the same? [y/N] ");
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        bail!("Not approved");
    }
    quick::approve(project, quick).map_err(|e| anyhow!(e))
}

fn add(name: &str, args: &[&str]) -> Result<()> {
    let mut run = None;
    let mut here = false;
    let mut text = None;
    for arg in args {
        match *arg {
            "--insert" if run.is_none() => run = Some(Run::Insert),
            "--send" if run.is_none() => run = Some(Run::Send),
            "--project" if !here => here = true,
            word if text.is_none() && !word.starts_with("--") => text = Some(word),
            _ => return Err(super::invalid()),
        }
    }
    let project = if here {
        let (active, mut trees) = super::discover(Path::new("."))?;
        Some(trees.swap_remove(active).project)
    } else {
        None
    };
    let quick = Quick {
        name: name.trim().to_owned(),
        text: text.ok_or_else(super::invalid)?.to_owned(),
        run: run.unwrap_or_default(),
        project,
    };
    quick::change(|all| {
        let same = |q: &Quick| q.name == quick.name && q.project == quick.project;
        if all.iter().any(same) {
            return Err(format!("There is already one named {:?}", quick.name));
        }
        all.push(quick);
        Ok(())
    })
    .map_err(|e| anyhow!(e))
}

fn remove(name: &str) -> Result<()> {
    let (_, entries) = load(Path::new("."))?;
    let entry = pick(&entries, name)?;
    ensure!(
        entry.source == Source::User,
        "{name:?} comes from the repository. Edit .slc.toml there"
    );
    quick::change(|all| {
        let i = quick::find(all, &entry.quick)?;
        all.remove(i);
        Ok(())
    })
    .map_err(|e| anyhow!(e))
}
