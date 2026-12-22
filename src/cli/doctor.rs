//! What this machine lacks, with the command for each problem.
use super::Command;
use crate::{
    doctor::{State, checks},
    sessions::clean,
};
use anyhow::{Result, bail};
use std::ffi::OsString;

pub(super) const COMMAND: Command = Command {
    about: "Check programs, hooks, skills and folders",
    usage: "slc doctor [--json]",
    notes: "doctor looks at the programs slc needs, the hooks and skills of the agents, the
session daemon, messages and private folders. It changes nothing, prints the
command for each problem and ends with 1 when there is one.",
    own_help: false,
    claims: |args| args[0] == "doctor",
    run: |args| run(&args[1..]),
};

fn run(args: &[OsString]) -> Result<()> {
    if !matches!(args, [] | [_]) || args.iter().any(|a| a != "--json") {
        return Err(super::invalid());
    }
    let checks = checks();
    let bad = checks.iter().filter(|c| c.state == State::Bad).count();
    if args.is_empty() {
        let mut area = "";
        for check in &checks {
            if check.area != area {
                area = check.area;
                println!("{area}");
            }
            let mark = check.state.mark();
            println!("  {mark} {:<18} {}", clean(&check.name), check.text);
            if let Some(command) = &check.command {
                println!("    {:<18} $ {}", "", clean(command));
            }
        }
    } else {
        let rows: Vec<_> = checks.iter().map(|c| c.json()).collect();
        println!("{:#}", serde_json::json!({"problems": bad, "checks": rows}));
    }
    match bad {
        0 => Ok(()),
        1 => bail!("1 problem"),
        n => bail!("{n} problems"),
    }
}
