//! `slc worktree setup`.
use super::{checkout, one_line, value};
use crate::{
    project_settings::{Script, Stores},
    setup::{self, After},
};
use anyhow::{Result, bail, ensure};
use std::{ffi::OsString, path::Path};

pub const HELP: &str = "Usage: slc worktree setup [FOLDER] [--approve-setup TEXT]

Run the project's setup command again in the worktree at FOLDER, by default
the current one. It runs in a new session, named on standard error, which
stays open when the command fails. TEXT must repeat a command from .slc.toml
exactly. This is the user's decision.";

pub fn run(args: &[OsString]) -> Result<()> {
    let mut folder = None;
    let mut given = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--approve-setup" {
            given = Some(value("--approve-setup", &mut args)?);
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
        Script::None => bail!("This project has no setup command. See slc project settings"),
        Script::Ready(text) => text,
        Script::Unapproved(text) => {
            super::super::project::settle(&stores, &tree.project, "setup", &text, given)?;
            settings = stores.load(&tree.project);
            text
        }
    };
    let id = setup::start(&tree, &settings, &text, &After::Close).map_err(one_line)?;
    eprintln!("slc: Setup runs in session #{id}");
    Ok(())
}
