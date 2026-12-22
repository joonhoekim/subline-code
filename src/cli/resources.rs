//! Processor, memory and disk use as text or JSON. It only reads.
use super::Command;
use crate::{
    resources::{
        Group, MEMORY, Meter, Owner,
        disk::{self, Tree},
        size,
    },
    sessions::clean,
};
use anyhow::{Error, Result};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

pub(super) const COMMAND: Command = Command {
    about: "Show memory, processor time and disk space",
    usage: "slc resources [--json] [--disk]",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "resources",
    run: |args| run(&args[1..]),
};

const HELP: &str = "
Show what each session uses, with all programs it started, and what the
session daemon uses. The processor time is watched for a moment first.
100% is one processor. A workbench counts in the session it runs in.

  --disk  Measure the worktrees of the project instead, and the folders in
          them that a build or a package manager fills again.
  --json  The same with every process, in bytes and percent. A number the
          system does not give is null.";

fn invalid() -> Error {
    Error::msg(format!("Usage: {}", COMMAND.usage))
}

fn run(args: &[OsString]) -> Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}\n{HELP}\n\nMemory is the {MEMORY}.", invalid());
        return Ok(());
    }
    let (mut as_json, mut on_disk) = (false, false);
    for arg in args {
        match arg.to_str() {
            Some("--json") if !as_json => as_json = true,
            Some("--disk") if !on_disk => on_disk = true,
            _ => return Err(invalid()),
        }
    }
    match on_disk {
        true => trees(as_json),
        false => running(as_json),
    }
}

fn running(as_json: bool) -> Result<()> {
    let mut sample = Meter::default().sample(false)?;
    // This command is no part of what it shows.
    let own = std::process::id();
    for group in &mut sample.groups {
        group.programs.retain(|p| p.process.pid() != own);
    }
    sample.groups.sort_by_key(|g| std::cmp::Reverse(g.memory()));
    let mut out = io::stdout().lock();
    if as_json {
        let groups: Vec<_> = sample.groups.iter().map(group_json).collect();
        let space = sample
            .memory
            .map(|m| json!({"available": m.free, "total": m.total}));
        let all = json!({
            "groups": groups, "memory": space, "processors": sample.processors,
            "memory_is": MEMORY,
        });
        writeln!(out, "{all}")?;
        return Ok(());
    }
    if let Some(m) = sample.memory {
        writeln!(out, "{} of {} memory free", size(m.free), size(m.total))?;
    }
    for group in &sample.groups {
        let (label, detail) = match &group.owner {
            Owner::Session {
                id, name, agent, ..
            } => {
                let agent = agent.as_deref().unwrap_or_default();
                (format!("#{id}  {}", clean(name)), clean(agent))
            }
            Owner::Daemon => ("Session daemon".into(), String::new()),
            Owner::Window => continue,
        };
        let cpu = group.cpu().map_or("–".into(), |c| format!("{c:.0}%"));
        let memory = group.memory().map_or("–".into(), size);
        let count = match group.programs.len() {
            0 => "cannot be read".into(),
            1 => "1 process".into(),
            n => format!("{n} processes"),
        };
        let detail = match detail.is_empty() {
            true => String::new(),
            false => format!("  {detail}"),
        };
        writeln!(out, "{memory:>8}  {cpu:>5}  {label}{detail}  {count}")?;
    }
    Ok(())
}

fn group_json(group: &Group) -> Value {
    let programs: Vec<_> = group
        .programs
        .iter()
        .map(|p| {
            json!({
                "pid": p.process.pid(), "parent": p.process.parent(), "name": p.name,
                "cpu": p.cpu, "memory": p.memory, "counts_shared_in_full": p.whole,
                "identity": p.process.identity(),
            })
        })
        .collect();
    let mut value = json!({
        "cpu": group.cpu(), "memory": group.memory(), "processes": programs,
    });
    let (kind, session) = match &group.owner {
        Owner::Session {
            id,
            name,
            agent,
            worker,
            own,
        } => (
            "session",
            Some(json!({
                "id": id, "name": name, "agent": agent, "worker": worker, "own": own
            })),
        ),
        Owner::Daemon => ("daemon", None),
        Owner::Window => ("window", None),
    };
    value["kind"] = kind.into();
    value["session"] = session.unwrap_or_default();
    value
}

fn trees(as_json: bool) -> Result<()> {
    let (active, all) = super::discover(Path::new("."))?;
    let project = all[active].project.clone();
    let roots: HashSet<_> = all.iter().map(|t| t.root.clone()).collect();
    let stop = AtomicBool::new(false);
    let mut trees: Vec<Tree> = all
        .iter()
        .filter(|t| t.project == project)
        .filter_map(|t| disk::measure(&t.root, &roots, &stop))
        .collect();
    trees.sort_by_key(|t| std::cmp::Reverse(t.total));
    let space = disk::space(&all[active].root);
    let mut out = io::stdout().lock();
    if as_json {
        let rows: Vec<_> = trees.iter().map(tree_json).collect();
        let space = space.map(|s| json!({"available": s.free, "total": s.total}));
        writeln!(out, "{}", json!({"worktrees": rows, "disk": space}))?;
        return Ok(());
    }
    if let Some(s) = space {
        writeln!(
            out,
            "{} of {} free on the disk",
            size(s.free),
            size(s.total)
        )?;
    }
    for tree in &trees {
        let root = clean(&tree.root.to_string_lossy());
        let unread = match tree.unread {
            0 => String::new(),
            n => format!("  {n} folders could not be read"),
        };
        writeln!(out, "{:>8}  {root}{unread}", size(tree.total))?;
        for (path, bytes) in &tree.built {
            let path = clean(&path.to_string_lossy());
            writeln!(out, "{:>8}    {path}", size(*bytes))?;
        }
    }
    Ok(())
}

fn tree_json(tree: &Tree) -> Value {
    let built: Vec<_> = tree
        .built
        .iter()
        .map(|(path, bytes)| json!({"path": path.to_string_lossy(), "bytes": bytes}))
        .collect();
    json!({
        "path": tree.root.to_string_lossy(), "bytes": tree.total, "built": built,
        "unread": tree.unread,
    })
}
