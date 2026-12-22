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
use std::{cell::Cell, ffi::OsString, io, path::Path};

pub use open::Startup;

pub struct Command {
    /// What it is for, in the list of `slc --help`.
    pub about: &'static str,
    /// Every form it has. The second word is its name.
    pub usage: &'static str,
    /// Lines below the forms on its own page. May be empty.
    pub notes: &'static str,
    /// Prints a longer page for `--help` itself.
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

/// The commands as `slc --help` lists them, by what a person is doing.
const GROUPS: &[(&str, &[&str])] = &[
    (
        "Projects and worktrees",
        &["project", "worktree", "context"],
    ),
    (
        "Agents and their work",
        &[
            "agent",
            "conversations",
            "continue",
            "notes",
            "quick",
            "auto",
            "task",
        ],
    ),
    ("Issues and pull requests", &["pr", "issue", "forge"]),
    (
        "In a session",
        &["open", "ask", "notify", "browser", "artifact", "windows"],
    ),
    ("Phone", &["telegram", "phone"]),
    (
        "This computer",
        &["doctor", "skill", "resources", "ports", "usage", "logs"],
    ),
];

thread_local! {
    /// The command at work, for what `invalid` says.
    static RUNNING: Cell<Option<&'static Command>> = const { Cell::new(None) };
}

impl Command {
    fn name(&self) -> &'static str {
        self.usage.split([' ', '\n']).nth(1).unwrap_or_default()
    }

    /// Its forms and what they do.
    fn page(&self) -> String {
        let usage = self.usage.replace('\n', "\n       ");
        match self.notes {
            "" => format!("Usage: {usage}"),
            notes => format!("Usage: {usage}\n\n{notes}"),
        }
    }
}

fn help() -> String {
    let mut text = format!(
        "Usage: {}\n       slc COMMAND --help\n\n{}",
        open::USAGE.replace('\n', "\n       "),
        open::NOTES
    );
    for (group, names) in GROUPS {
        text += &format!("\n{group}\n");
        for command in names
            .iter()
            .filter_map(|n| COMMANDS.iter().find(|c| c.name() == *n))
        {
            text += &format!("  {:<14} {}\n", command.name(), command.about);
        }
    }
    text.truncate(text.trim_end().len());
    text
}

/// For arguments that match no form of the command at work.
fn invalid() -> anyhow::Error {
    anyhow::Error::msg(RUNNING.get().map_or_else(help, Command::page))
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
    let asks = |a: &OsString| a == "--help" || a == "-h";
    if command.is_none_or(|c| !c.own_help) && args.iter().any(asks) {
        println!("{}", command.map_or_else(help, Command::page));
        return Ok(None);
    }
    if command.is_none() && args.first().is_some_and(|a| a == "--version") {
        println!("slc {}", env!("CARGO_PKG_VERSION"));
        return Ok(None);
    }
    let Some(command) = command else {
        return open::run(&args).map(Some);
    };
    RUNNING.set(Some(command));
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
    fn help_lists_every_command_once_and_each_first_word_reaches_one() {
        let help = help();
        assert!(help.lines().count() < 50 && help.lines().all(|l| l.len() <= 80));
        let listed: Vec<_> = GROUPS.iter().flat_map(|(_, names)| *names).collect();
        assert_eq!(listed.len(), COMMANDS.len());
        for command in COMMANDS {
            let line = format!("  {:<14} {}", command.name(), command.about);
            assert_eq!(help.matches(&line).count(), 1, "{line}");
            for line in command.usage.lines() {
                let words: Vec<_> = line.split(' ').skip(1).map(OsString::from).collect();
                let claimed = COMMANDS.iter().filter(|c| (c.claims)(&words)).count();
                assert_eq!(claimed, 1, "{line}");
            }
        }
        assert!(!COMMANDS.iter().any(|c| (c.claims)(&["./task".into()])));
    }
}
