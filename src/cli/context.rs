//! The checkout a command runs in, and its siblings.
use super::Command;
use crate::sessions::clean;
use anyhow::Result;
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    about: "Show this checkout, its worktrees and what can be done",
    usage: "slc context [FOLDER]",
    notes: "context prints the current checkout, related worktrees and available actions.",
    own_help: false,
    // An assigned worker asks for its brief with the same word.
    claims: |args| args[0] == "context" && !super::task::handles(args),
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    if args.len() > 2 {
        return Err(super::invalid());
    }
    let path = args.get(1).map_or(Path::new("."), Path::new);
    let (active, trees) = super::discover(path)?;
    let tree = &trees[active];
    println!(
        "Project  {}\nCurrent  {}\nWorktrees",
        clean(&tree.project.to_string_lossy()),
        clean(&tree.root.to_string_lossy())
    );
    for (i, t) in trees.iter().enumerate() {
        println!(
            "{} {}  {}",
            if i == active { "*" } else { " " },
            clean(&t.branch),
            clean(&t.root.to_string_lossy())
        )
    }
    if tree.git {
        println!(
            "Create with slc worktree add BRANCH --repo FOLDER [--base REF | --existing] [--path PATH]."
        );
    }
    println!("Use slc task --help for assignments and subline-terminal for sessions.");
    Ok(())
}
