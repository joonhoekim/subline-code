//! Where the errors of the workbench are.
use super::Command;
use crate::logs;
use anyhow::{Error, Result};
use std::ffi::OsString;

pub(super) const COMMAND: Command = Command {
    about: "Show the log of the workbench",
    usage: "slc logs [-n LINES]",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "logs",
    run: |args| run(&args[1..]),
};

const HELP: &str = "
Print the path of the workbench's log and its last lines, 20 by default.
It holds failures and the place of a crash, with UTC times. Contents of
terminals and files, typed text and prompts are never written there.
The session daemon has its own: subline-terminal logs";

fn run(args: &[OsString]) -> Result<()> {
    let args: Vec<_> = args.iter().map(|a| a.to_str()).collect();
    let invalid = || Error::msg(format!("Usage: {}", COMMAND.usage));
    match args[..] {
        [] => logs::show(20),
        [Some("-n"), Some(count)] => logs::show(count.parse().map_err(|_| invalid())?),
        [Some("--help" | "-h")] => {
            println!("{}\n{HELP}", invalid());
            Ok(())
        }
        _ => Err(invalid()),
    }
}
