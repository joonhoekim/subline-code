//! Create a worktree with the same rules as the window.
mod add;

use super::Command;
use anyhow::{Error, Result, ensure};
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    usage: "slc worktree add BRANCH [--repo FOLDER] [--base REF | --existing] [--path FOLDER]",
    notes: "worktree add starts at the project's base setting, or HEAD. Relative paths
resolve inside the source checkout. With no --path the project's worktrees
setting names the folder, by default PROJECT-BRANCH beside the main checkout.
Success prints its path. See worktree add --help.",
    own_help: true,
    claims: |args| args[0] == "worktree",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", add::HELP);
        return Ok(());
    }
    match args.get(1) {
        Some(op) if op == "add" => add::run(&args[2..]),
        _ => Err(super::invalid()),
    }
}

/// The value after an option.
fn value<'a>(name: &str, args: &mut std::slice::Iter<'a, OsString>) -> Result<&'a str> {
    let value = args.next().and_then(|s| s.to_str());
    value
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::msg(format!("{name} needs a value")))
}

/// An error text from Git or a file, on one line.
fn one_line(error: impl AsRef<str>) -> Error {
    Error::msg(crate::sessions::clean(&error.as_ref().replace('\n', " ")))
}

fn checkout(folder: &Path) -> Result<crate::projects::Tree> {
    let (i, mut trees) = super::discover(folder)?;
    ensure!(trees[i].git, "A Git checkout is required");
    Ok(trees.swap_remove(i))
}
