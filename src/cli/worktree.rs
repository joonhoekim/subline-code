//! Create a worktree with the same rules as the form in the window.
use super::Command;
use crate::{add, sessions::clean};
use anyhow::{Result, anyhow, ensure};
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    usage: "slc worktree add BRANCH [--repo FOLDER] [--base REF | --existing] [--path FOLDER]",
    notes: "worktree add starts at HEAD by default. Relative paths resolve inside the
source checkout. With no --path the target is a sibling of the main checkout
named PROJECT-BRANCH with slashes replaced by hyphens. Success prints its path.",
    own_help: false,
    claims: |args| args[0] == "worktree",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    let path = parse(&args[1..])?
        .run()
        .map_err(|e| anyhow!(clean(&e.replace('\n', " "))))?;
    println!("{}", path.display());
    Ok(())
}

fn parse(args: &[OsString]) -> Result<add::Request> {
    let fail = super::invalid;
    let [op, name, rest @ ..] = args else {
        return Err(fail());
    };
    if op != "add" {
        return Err(fail());
    }
    let mut repo = Path::new(".");
    let mut base = None;
    let mut target = None;
    let mut existing = false;
    let mut options = rest.iter();
    while let Some(arg) = options.next() {
        match arg.to_str() {
            Some("--repo") => repo = Path::new(options.next().ok_or_else(fail)?),
            Some("--existing") if base.is_none() => existing = true,
            Some("--base") if !existing && base.is_none() => {
                base = Some(
                    options
                        .next()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(fail)?,
                )
            }
            Some("--path") if target.is_none() => {
                target = Some(
                    options
                        .next()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(fail)?,
                )
            }
            _ => return Err(fail()),
        }
    }
    let (i, trees) = super::discover(repo)?;
    ensure!(trees[i].git, "A Git checkout is required");
    Ok(add::Request {
        source: trees[i].clone(),
        branch: name.to_str().ok_or_else(fail)?.into(),
        base: base.unwrap_or_default().into(),
        existing,
        path: target.unwrap_or_default().into(),
    })
}
