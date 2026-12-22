//! Which service a checkout uses, and why it cannot be read.
use super::Command;
use anyhow::{Result, bail};
use serde_json::json;
use std::{ffi::OsString, path::PathBuf};
use subline_forge::{Problem, Programs, status};

pub(super) const COMMAND: Command = Command {
    about: "Check the access to GitHub or GitLab",
    usage: "slc forge status [--repo FOLDER] [--json]",
    notes: "forge status checks access to GitHub or GitLab through gh or glab and names the
command that fixes a problem.",
    own_help: false,
    claims: |args| args[0] == "forge",
    run,
};

fn problem_json(problem: &Problem) -> serde_json::Value {
    json!({
        "code": problem.code(),
        "message": problem.message(),
        "fix": problem.fix(),
    })
}

fn run(args: &[OsString]) -> Result<()> {
    let mut options = super::words(&args[1..])?;
    let root = PathBuf::from(options.take("--repo")?.unwrap_or_else(|| ".".into()));
    let as_json = options.flag("--json");
    if options.0 != ["status"] {
        return Err(super::invalid());
    }
    let found = status::check(&root, &Programs::default());
    if as_json {
        let remotes = found.remotes.iter();
        let remotes = remotes
            .map(|(name, address, used)| json!({"name": name, "address": address, "used": used}));
        let accounts = found.accounts.iter();
        let accounts =
            accounts.map(|a| json!({"name": a.name, "active": a.active, "valid": a.valid}));
        let value = json!({
            "ok": found.problem.is_none(),
            "repository": found.repo,
            "found_from": found.found,
            "remotes": remotes.collect::<Vec<_>>(),
            "accounts": accounts.collect::<Vec<_>>(),
            "problem": found.problem.as_ref().map(problem_json),
        });
        println!("{value}");
    } else {
        for (name, address, used) in &found.remotes {
            println!(
                "Remote      {name}  {address}{}",
                if *used { "  (used)" } else { "" }
            );
        }
        if let Some(repo) = &found.repo {
            println!("Repository  {repo}  ({})", repo.kind.name());
        }
        if let Some(name) = &found.found {
            println!("Found from  {name}, its fork or its old name");
        }
        for account in &found.accounts {
            let mut notes = vec![];
            if account.active {
                notes.push("in use");
            }
            if !account.valid {
                notes.push("login failed");
            }
            println!("Account     {}  {}", account.name, notes.join(", "));
        }
        match &found.problem {
            None => println!("Ready       Issues and pull requests can be read"),
            Some(problem) => {
                println!("Problem     {}", problem.message());
                if let Some(fix) = problem.fix() {
                    println!("Fix         {fix}");
                }
            }
        }
    }
    if found.problem.is_some() {
        bail!("Issues and pull requests cannot be read");
    }
    Ok(())
}
