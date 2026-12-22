//! Create, prepare and remove worktrees with the same rules as the window.
pub(super) mod add;
mod links;
mod remove;
mod setup;

pub(crate) use add::read;

use super::Command;
use anyhow::{Error, Result, ensure};
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    about: "Add, prepare, link and remove worktrees",
    usage: "slc worktree add BRANCH [--repo FOLDER] [--base REF | --existing] [--path FOLDER]
slc worktree add BRANCH ... [--agent NAME [--prompt TEXT | --prompt-file FILE] | -- PROGRAM ARGS]
slc worktree add --from NUMBER|URL [BRANCH] ...
slc worktree link|unlink NUMBER|URL [--repo FOLDER]
slc worktree links [--repo FOLDER] [--json]
slc worktree setup [FOLDER] [--approve-setup TEXT]
slc worktree remove FOLDER [--dry-run [--json]] [--delete-branch]",
    notes: "worktree add starts at the project's base setting, or HEAD. Relative paths
resolve inside the source checkout. With no --path the project's worktrees
setting names the folder, by default PROJECT-BRANCH beside the main checkout.
Success prints its path. With --from the name and commits come from an issue or
a pull request, and an existing worktree for it is printed instead. See worktree add --help and worktree remove --help.",
    own_help: true,
    claims: |args| args[0] == "worktree",
    run,
};

type Run = fn(&[OsString]) -> Result<()>;

fn run(args: &[OsString]) -> Result<()> {
    let help = args.iter().take_while(|a| *a != "--");
    let help = help.into_iter().any(|a| a == "--help" || a == "-h");
    let (op, rest) = match args.get(1) {
        Some(op) => (op.to_str().unwrap_or_default(), &args[2..]),
        None => ("", &args[..0]),
    };
    let (page, run): (&str, Run) = match op {
        "add" => (add::HELP, add::run),
        "setup" => (setup::HELP, setup::run),
        "remove" => (remove::HELP, remove::run),
        "link" => (links::HELP, links::link),
        "links" => (links::HELP, links::list),
        "unlink" => (links::HELP, links::unlink),
        _ if help => {
            println!("{}\n\n{}\n{}", add::HELP, setup::HELP, remove::HELP);
            println!("\n{}", links::HELP);
            return Ok(());
        }
        _ => return Err(super::invalid()),
    };
    if help {
        println!("{page}");
        return Ok(());
    }
    run(rest)
}

/// The value after an option.
pub(super) fn value<'a>(name: &str, args: &mut std::slice::Iter<'a, OsString>) -> Result<&'a str> {
    let value = args.next().and_then(|s| s.to_str());
    value
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::msg(format!("{name} needs a value")))
}

/// An error text from Git or a file, on one line.
pub(super) fn one_line(error: impl AsRef<str>) -> Error {
    Error::msg(crate::sessions::clean(&error.as_ref().replace('\n', " ")))
}

pub(super) fn checkout(folder: &Path) -> Result<crate::projects::Tree> {
    let (i, mut trees) = super::discover(folder)?;
    ensure!(trees[i].git, crate::advice::no_checkout(folder));
    Ok(trees.swap_remove(i))
}
