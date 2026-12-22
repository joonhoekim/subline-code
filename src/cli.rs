//! The command line. Each family has a file that owns its arguments, its help
//! and what it does. The table below is the only place that lists them.
mod after_limit;
mod agent;
pub(crate) mod artifact;
mod ask;
mod auto;
mod browser;
mod context;
mod conversations;
mod doctor;
mod forge;
mod issue;
mod logs;
mod notes;
mod notify;
mod open;
mod phone;
mod ports;
mod project;
mod pull;
mod quick;
mod resources;
mod show;
mod skill;
mod task;
mod task_start;
mod telegram;
mod terminal;
mod usage;
mod windows;
mod worker;
mod worktree;

pub(crate) use worktree::read as read_text;

use crate::{
    projects::{self, Tree},
    tasks::Options,
};
use anyhow::Result;
use std::{ffi::OsString, io, path::Path};

pub use open::Startup;

pub struct Command {
    /// Lines for the usage block at the top of `slc --help`.
    pub usage: &'static str,
    /// Lines for the notes below it. May be empty.
    pub notes: &'static str,
    /// Prints its own page for `--help`. Otherwise the shared page appears.
    pub own_help: bool,
    /// Whether these arguments, starting with the first word, belong here.
    /// Anything unclaimed is a list of folders to open.
    pub claims: fn(&[OsString]) -> bool,
    pub run: fn(&[OsString]) -> Result<()>,
}

const COMMANDS: &[Command] = &[
    agent::COMMAND,
    show::COMMAND,
    windows::COMMAND,
    artifact::COMMAND,
    browser::COMMAND,
    ports::COMMAND,
    resources::COMMAND,
    logs::COMMAND,
    project::COMMAND,
    quick::COMMAND,
    context::COMMAND,
    notes::COMMAND,
    ask::COMMAND,
    phone::COMMAND,
    telegram::COMMAND,
    notify::COMMAND,
    usage::COMMAND,
    after_limit::COMMAND,
    skill::COMMAND,
    doctor::COMMAND,
    conversations::COMMAND,
    forge::COMMAND,
    issue::COMMAND,
    pull::COMMAND,
    task::COMMAND,
    worktree::COMMAND,
    auto::COMMAND,
];

fn help() -> String {
    let mut lines = vec![open::USAGE];
    lines.extend(COMMANDS.iter().map(|c| c.usage));
    let mut notes = vec![open::NOTES];
    notes.extend(COMMANDS.iter().map(|c| c.notes).filter(|s| !s.is_empty()));
    format!(
        "Usage: {}\n\n{}",
        lines.join("\n").replace('\n', "\n       "),
        notes.join("\n")
    )
}

/// For arguments that match no form of a command without a page of its own.
fn invalid() -> anyhow::Error {
    anyhow::Error::msg(help())
}

/// The words of a command, which have to be text.
fn words(args: &[OsString]) -> Result<Options> {
    let words = args.iter().map(|a| a.to_str().map(str::to_owned));
    let words: Option<Vec<_>> = words.collect();
    words.map(Options).ok_or_else(invalid)
}

/// After all options were taken, only plain words may be left.
fn no_flags(options: &Options) -> Result<()> {
    match options.0.iter().any(|w| w.starts_with("--")) {
        true => Err(invalid()),
        false => Ok(()),
    }
}

/// For a command that reaches the user, run in a worker's session without the
/// worker's binding.
fn cut_off(command: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "this session belongs to a worker, and its messages go to the lead. Use the command prefix from the brief: PREFIX {command}"
    )
}

/// None once a command has done its work, or the window to open.
pub fn run(args: Vec<OsString>) -> io::Result<Option<Startup>> {
    let command = args
        .first()
        .and_then(|_| COMMANDS.iter().find(|c| (c.claims)(&args)));
    if command.is_none_or(|c| !c.own_help) && args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help());
        return Ok(None);
    }
    let Some(command) = command else {
        return open::run(&args).map(Some);
    };
    (command.run)(&args).map_err(|e| io::Error::other(format!("{e:#}")))?;
    Ok(None)
}

pub(crate) fn discover(path: &Path) -> io::Result<(usize, Vec<Tree>)> {
    let path = path.canonicalize()?;
    let trees = projects::direct(std::slice::from_ref(&path));
    let active = trees
        .iter()
        .enumerate()
        .filter(|(_, t)| path.starts_with(&t.root))
        .max_by_key(|(_, t)| t.root.components().count())
        .map(|(i, _)| i)
        .ok_or_else(|| io::Error::other("No checkout found"))?;
    Ok((active, trees))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_command_and_each_first_word_reaches_one() {
        let help = help();
        for command in COMMANDS {
            for line in command.usage.lines() {
                assert!(help.contains(line), "{line}");
                let words: Vec<_> = line.split(' ').skip(1).map(OsString::from).collect();
                let claimed = COMMANDS.iter().filter(|c| (c.claims)(&words)).count();
                assert_eq!(claimed, 1, "{line}");
            }
        }
        assert!(!COMMANDS.iter().any(|c| (c.claims)(&["./task".into()])));
    }
}
