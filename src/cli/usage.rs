//! Usage figures handed over by an agent's status line.
use super::Command;

pub(super) const COMMAND: Command = Command {
    usage: "slc usage claude",
    notes: "usage claude reads status line JSON on stdin and saves usage percentages, reset
times and the size of the context.",
    own_help: false,
    claims: |args| args[0] == "usage" && args.len() == 2 && args[1] == "claude",
    run: |_| Ok(crate::usage::status_line()?),
};
