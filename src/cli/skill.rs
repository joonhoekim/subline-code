//! The skill for agents: print it, write it and compare the copies.
use super::Command;
use crate::{
    sessions::clean,
    skill::{self, FILES, Home, Written, install},
};
use anyhow::{Error, Result, bail};
use std::{ffi::OsString, fs, path::Path};

pub(super) const COMMAND: Command = Command {
    about: "Teach agents to use slc",
    usage: "slc skill [browser | lead]
slc skill install [DIR | --dry-run]
slc skill check
slc skill update",
    notes: "skill prints what teaches an agent to use slc. skill install writes it for the
agents found here, or into DIR. skill check shows what differs in the copies
there and ends with 1 when any does. skill update replaces those, except behind a link.
A file you edited is kept beside the new one, and the command says where.",
    own_help: false,
    claims: |args| args[0] == "skill",
    run: |args| run(&args[1..]),
};

fn run(args: &[OsString]) -> Result<()> {
    let home = || Home::user().map_err(Error::msg);
    let written = |all: Vec<Written>| {
        for one in &all {
            println!("{}", clean(&one.folder.to_string_lossy()));
            for copy in &one.kept {
                eprintln!("Your version is kept in {}", clean(&copy.to_string_lossy()));
            }
        }
        all.is_empty()
    };
    match args {
        [] => print!("{}", FILES[0].1),
        [part] if part == "browser" => print!("{}", FILES[1].1),
        [part] if part == "lead" => print!("{}", FILES[2].1),
        [op, flag] if op == "install" && flag == "--dry-run" => {
            for folder in home()?.lacking().map_err(Error::msg)? {
                for (name, text) in FILES {
                    let path = folder.join(skill::NAME).join(name);
                    let path = clean(&path.to_string_lossy());
                    println!("+ {path} ({} lines)", text.lines().count());
                }
            }
        }
        [op, dir] if op == "install" => {
            written(vec![install(Path::new(dir)).map_err(Error::msg)?]);
        }
        [op] if op == "install" => {
            let home = home()?;
            if written(home.install_for_agents().map_err(Error::msg)?) {
                eprintln!("Every agent found here has the skill already. See slc skill check");
            }
        }
        [op] if op == "update" => {
            let home = home()?;
            let mut linked = false;
            for copy in home.copies().iter().filter(|c| !c.differs.is_empty()) {
                if let Some(link) = &copy.link {
                    let (at, to) = (copy.folder.to_string_lossy(), link.to_string_lossy());
                    eprintln!("{} is a link to {} and stays", clean(&at), clean(&to));
                    linked = true;
                }
            }
            if written(home.update().map_err(Error::msg)?) && !linked {
                eprintln!("No copy needs an update");
            }
        }
        [op] if op == "check" => check(&home()?)?,
        _ => return Err(super::invalid()),
    }
    Ok(())
}

fn check(home: &Home) -> Result<()> {
    let copies = home.copies();
    if copies.is_empty() {
        println!("No agent has the skill. Give it to those found with slc skill install");
        return Ok(());
    }
    let mut differ = false;
    for copy in copies {
        let folder = clean(&copy.folder.to_string_lossy());
        if copy.differs.is_empty() {
            println!("{folder} · as in this version");
            continue;
        }
        differ = true;
        match &copy.link {
            Some(link) => println!(
                "{folder} · differs, and is a link to {}. Update that yourself",
                clean(&link.to_string_lossy())
            ),
            None => println!("{folder} · differs. slc skill update replaces it"),
        }
        for (name, text) in FILES.iter().filter(|(n, _)| copy.differs.contains(n)) {
            let there = fs::read_to_string(copy.folder.join(name)).unwrap_or_default();
            println!("  {name}");
            for line in skill::changed(&there, text) {
                println!("  {}", clean(&line));
            }
        }
    }
    if differ {
        bail!("The skill of an agent is from another version");
    }
    Ok(())
}
