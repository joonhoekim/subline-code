//! `slc worktree setup`.
use super::{checkout, one_line, value};
use crate::{
    cli::terminal,
    held, include,
    project_settings::{Script, Settings, Stores},
    projects::Tree,
    setup::{self, After},
};
use anyhow::{Result, bail, ensure};
use std::{ffi::OsString, path::Path, sync::Arc};

pub const HELP: &str = "Usage: slc worktree setup [FOLDER] [--approve-setup TEXT]
                          [--copy | --no-copy]

Run the project's setup command again in the worktree at FOLDER, by default
the current one. It runs in a new session, named on standard error, which
stays open when the command fails. TEXT must repeat a command from .slc.toml
exactly. This is the user's decision.

A worktree for a pull request from a fork was made without the ignored files
that the project copies, such as .env. They are named first and copied when the
user agrees, before the setup command runs. Without a terminal give --copy,
which is the user's decision, or --no-copy.";

pub fn run(args: &[OsString]) -> Result<()> {
    let mut folder = None;
    let mut given = None;
    let mut copy = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--approve-setup" {
            given = Some(value("--approve-setup", &mut args)?);
        } else if arg == "--copy" || arg == "--no-copy" {
            copy = Some(arg == "--copy");
        } else {
            ensure!(
                folder.is_none() && !arg.as_encoded_bytes().starts_with(b"-"),
                "Unexpected {:?}. See slc worktree setup --help",
                arg.to_string_lossy()
            );
            folder = Some(Path::new(arg));
        }
    }
    let tree = checkout(folder.unwrap_or(Path::new(".")))?;
    let stores = Stores::user();
    let mut settings = stores.load(&tree.project);
    for problem in &settings.problems {
        eprintln!("slc: {}", one_line(problem.to_string()));
    }
    let text = match settings.script("setup") {
        Script::None => String::new(),
        Script::Ready(text) => text,
        Script::Unapproved(text) => {
            super::super::project::settle(&stores, &tree.project, "setup", &text, given)?;
            settings = stores.load(&tree.project);
            text
        }
    };
    let from = held::source(&tree.root).map_err(one_line)?;
    let mut copied = false;
    if let Some(from) = &from {
        copied = copy_held(&tree, from, &settings, copy)?;
    }
    if text.is_empty() {
        ensure!(
            copied,
            "This project has no setup command. See slc project settings"
        );
        return Ok(());
    }
    let id = setup::start(&tree, &settings, &text, &After::Close).map_err(one_line)?;
    eprintln!("slc: Setup runs in session #{id}");
    Ok(())
}

/// The files that stayed out of a fork's code. True when nothing is missing
/// any more.
fn copy_held(tree: &Tree, from: &Path, settings: &Settings, copy: Option<bool>) -> Result<bool> {
    let plan = held::plan(from, settings).map_err(one_line)?;
    if plan.is_empty() || copy == Some(false) {
        return Ok(false);
    }
    eprintln!("Left out of this worktree, because its commits come from a fork:\n");
    terminal::quote(&held::names(&plan).join("\n"));
    eprintln!();
    let question = format!("Copy {} into the fork's code?", plan.summary());
    let agreed = match copy {
        Some(copy) => copy,
        None if terminal::present() => terminal::agrees(&question)?,
        None => bail!(
            "{question} They can hold secrets, so this is the user's decision, and nothing \
             was run. Use --copy or --no-copy"
        ),
    };
    if agreed {
        let notes = include::copy(&plan, &tree.root, &Arc::default()).map_err(one_line)?;
        for note in include::notes(notes) {
            eprintln!("slc: {}", one_line(note));
        }
        held::clear(&tree.root).map_err(one_line)?;
        eprintln!("slc: Files copied");
    }
    Ok(agreed)
}
