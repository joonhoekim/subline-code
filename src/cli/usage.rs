//! Usage figures handed over by an agent's status line.
use super::Command;

pub(super) const COMMAND: Command = Command {
    about: "Read the usage limits from a status line",
    usage: "slc usage claude",
    notes: "usage claude reads status line JSON on stdin and saves usage percentages, reset
times and the size of the context.",
    own_help: false,
    claims: |args| args[0] == "usage",
    run: |args| match args {
        [_, what] if what == "claude" => Ok(crate::usage::status_line()?),
        _ => Err(super::invalid()),
    },
};
