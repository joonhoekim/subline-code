//! The open windows.
use super::Command;
use crate::channel::client;
use anyhow::{Result, ensure};
use std::ffi::OsString;

pub(super) const COMMAND: Command = Command {
    about: "List the open windows",
    usage: "slc windows [--json]",
    notes: "windows lists the open slc windows for --window.",
    own_help: false,
    claims: |args| args[0] == "windows",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    let json = args.get(1).is_some_and(|a| a == "--json");
    ensure!(args.len() == 1 + usize::from(json), super::invalid());
    let found = client::windows(None)?;
    if json {
        let rows: Vec<_> = (found.windows.iter())
            .map(|w| {
                let worktree = w.worktree.as_ref().map(|p| p.to_string_lossy());
                serde_json::json!({"window": w.id, "layout": w.layout, "session": w.session, "worktree": worktree})
            })
            .collect();
        println!("{}", serde_json::Value::Array(rows));
        return Ok(());
    }
    for window in &found.windows {
        println!("{}", window.describe());
    }
    for id in &found.busy {
        println!("{id}  does not answer");
    }
    if found.windows.is_empty() && found.busy.is_empty() {
        println!("No slc window is open");
    }
    Ok(())
}
