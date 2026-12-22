//! `slc notify`: one message to the user. A worker's goes to its lead.
use super::{Command, cut_off, words};
use crate::{
    notify,
    tasks::{Whose, here, is_worker, state_dir},
};
use anyhow::{Result, ensure};
use std::ffi::OsString;
use subline_core::Store;

pub(super) const COMMAND: Command = Command {
    about: "Send the user a message",
    usage: "slc notify TEXT [--title TITLE]",
    notes: "",
    own_help: true,
    // The task commands have the one of a worker.
    claims: |args| args[0] == "notify" && !is_worker(),
    run,
};

const HELP: &str = "Usage: slc notify TEXT [--title TITLE]

Send one message to the user's phone or wherever push.command of the
subline-terminal settings sends it. The project's name is put before it.
Use it for a result or a problem the user waits for, not for progress.

A worker's message goes to its lead's inbox instead, unless the lead let
that worker reach the user (slc task start T1 --notify, slc task notify R1 on).";

fn run(args: &[OsString]) -> Result<()> {
    let mut options = words(&args[1..])?;
    if options.flag("--help") || options.flag("-h") || options.0.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let title = options.take("--title")?;
    ensure!(
        options.0.len() == 1 && !options.0[0].starts_with("--"),
        "expected one message in quotes, see slc notify --help"
    );
    let text = notify::text(&options.0[0])?;
    // An agent may have dropped the variables that make this a worker's shell.
    let db = Store::reader(&state_dir()?)?;
    if let Some(Whose::Worker(_)) = here(db.as_ref())? {
        return Err(cut_off("notify 'TEXT'"));
    }
    let root = std::env::current_dir()?;
    let title = notify::title(&root, None, title.as_deref());
    notify::report(notify::push(None, title, text)?)
}
