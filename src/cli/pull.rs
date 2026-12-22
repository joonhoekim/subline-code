//! Pull requests of worktrees.
use super::Command;
use crate::forge::pulls;
use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(super) const COMMAND: Command = Command {
    usage: "slc pr status [--repo FOLDER] [--json]",
    notes: "pr status prints the pull request of each worktree of the project.",
    own_help: false,
    claims: |args| args[0] == "pr",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    let mut options = super::words(&args[1..])?;
    let as_json = options.flag("--json");
    let root = PathBuf::from(options.take("--repo")?.unwrap_or_else(|| ".".into()));
    if options.0 != ["status"] {
        return Err(super::invalid());
    }
    status(&root, as_json)
}

/// The checkout at `root` and all worktrees of its project.
fn project(root: &Path) -> Result<(PathBuf, Vec<(PathBuf, String)>)> {
    let (i, trees) = super::discover(root)?;
    let here = &trees[i];
    ensure!(here.git, "A Git checkout is required");
    let project = trees.iter().filter(|t| t.git && t.project == here.project);
    let all = project.map(|t| (t.root.clone(), t.branch.clone()));
    Ok((here.root.clone(), all.collect()))
}

fn status(root: &Path, as_json: bool) -> Result<()> {
    let (here, trees) = project(root)?;
    let (_, changes) = pulls::look(&here, &trees)?;
    if as_json {
        let rows = trees.iter().map(|(root, branch)| {
            json!({
                "worktree": root.to_string_lossy(),
                "branch": branch,
                "pull_request": changes.get(root),
            })
        });
        println!("{}", json!(rows.collect::<Vec<_>>()));
        return Ok(());
    }
    for (root, branch) in &trees {
        let branch = crate::sessions::clean(branch);
        let Some(change) = changes.get(root) else {
            println!("{branch}  no pull request");
            continue;
        };
        println!("{branch}  #{}  {}", change.number, change.title);
        println!("  {}", change.summary());
        for check in &change.checks.failing {
            println!("  failing: {}  {}", check.name, check.url);
        }
        println!("  {}", change.url);
    }
    Ok(())
}
