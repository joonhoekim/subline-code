//! The shared project list.
use super::Command;
use crate::{discovery, registry, sessions::clean};
use anyhow::{Result, ensure};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(super) const COMMAND: Command = Command {
    usage: "slc project add FOLDER
slc project scan FOLDER
slc project add --recursive FOLDER
slc project remove FOLDER
slc project list",
    notes: "",
    own_help: false,
    claims: |args| args[0] == "project",
    run,
};

fn print(paths: Vec<PathBuf>) {
    for path in paths {
        println!("{}", clean(&path.to_string_lossy()));
    }
}

fn scan(dir: &OsString) -> Result<Vec<PathBuf>> {
    Ok(discovery::scan(Path::new(dir), &Default::default())?)
}

fn run(args: &[OsString]) -> Result<()> {
    match &args[1..] {
        [cmd] if cmd == "list" => print(registry::read()?),
        [cmd, dir] if cmd == "add" => {
            registry::add(Path::new(dir))?;
        }
        [cmd, dir] if cmd == "scan" => print(scan(dir)?),
        [cmd, flag, dir] if cmd == "add" && flag == "--recursive" => {
            let paths = scan(dir)?;
            ensure!(!paths.is_empty(), "No Git repositories found");
            registry::import(&paths)?;
        }
        [cmd, dir] if cmd == "remove" => {
            registry::remove(Path::new(dir))?;
        }
        _ => return Err(super::invalid()),
    }
    Ok(())
}
