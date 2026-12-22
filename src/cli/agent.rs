//! List the agents this machine can start, and start one in a session.
use super::Command;
use crate::{
    agents::{catalog, launcher},
    sessions::clean,
};
use anyhow::{Context, Result, anyhow, bail};
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    usage: "slc agent list [--json]
slc agent start NAME [--prompt TEXT] [FOLDER]",
    notes: "agent list shows the coding agents on PATH and those in slc/agents.json in the
configuration folder. agent start opens one in a session of its own and prints
the session number. The folder defaults to the current one.",
    own_help: false,
    claims: |args| args[0] == "agent" && args.get(1).is_some_and(|a| a == "list" || a == "start"),
    run: |args| run(&args[1..]),
};

fn run(args: &[OsString]) -> Result<()> {
    match args {
        [op] if op == "list" => list(false),
        [op, flag] if op == "list" && flag == "--json" => list(true),
        [op, name, rest @ ..] if op == "start" => start(name, rest),
        _ => Err(super::invalid()),
    }
}

fn list(json: bool) -> Result<()> {
    let (all, problem) = catalog::all();
    if json {
        let rows: Vec<_> = all
            .iter()
            .map(|a| {
                serde_json::json!({
                    "id": a.id,
                    "name": a.name,
                    "command": a.command,
                    "installed": a.installed(),
                    "prompt": a.prompt != catalog::Prompt::None,
                    "resume": !a.resume.is_empty(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        let installed = catalog::catalog();
        for agent in &installed {
            let command = launcher::shown(&agent.command);
            println!("{:<14} {:<16} {command}", agent.id, agent.name);
        }
        if installed.is_empty() {
            let file = catalog::file().unwrap_or_default();
            println!(
                "No known agent on PATH. Add one in {}",
                clean(&file.to_string_lossy())
            );
        }
    }
    if let Some(problem) = problem {
        bail!(clean(&problem));
    }
    Ok(())
}

fn start(name: &OsString, args: &[OsString]) -> Result<()> {
    let mut prompt = None;
    let mut folder = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--prompt" && prompt.is_none() {
            let text = rest.next().ok_or_else(super::invalid)?;
            prompt = Some(text.to_str().context("Use a UTF-8 prompt")?);
        } else if folder.is_none() && !arg.as_encoded_bytes().starts_with(b"--") {
            folder = Some(Path::new(arg));
        } else {
            return Err(super::invalid());
        }
    }
    let folder = folder.unwrap_or(Path::new("."));
    let root = folder
        .canonicalize()
        .with_context(|| format!("Folder unavailable: {}", folder.display()))?;
    let (active, mut trees) = super::discover(&root)?;
    let tree = trees.swap_remove(active);
    let (agents, problem) = catalog::all();
    let Some(agent) = agents.iter().find(|a| Some(a.id.as_str()) == name.to_str()) else {
        let names: Vec<_> = agents.iter().map(|a| a.id.as_str()).collect();
        let note = problem.map(|p| format!(" ({p})")).unwrap_or_default();
        bail!(
            "Unknown agent {:?}. Use one of {}{}",
            clean(&name.to_string_lossy()),
            names.join(", "),
            clean(&note)
        );
    };
    let command = agent
        .start(prompt.unwrap_or_default())
        .map_err(|e| anyhow!(e))?;
    let id =
        launcher::start(agent, &tree.project, &root, command).map_err(|e| anyhow!(clean(&e)))?;
    println!("#{id}");
    Ok(())
}
