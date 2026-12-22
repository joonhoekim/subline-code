//! Questions on the terminal of a command. Output for programs stays on
//! standard output, so everything here goes to standard error.
use std::io::{self, BufRead, IsTerminal, Write};

/// Whether a person can read a question here and answer it.
pub fn present() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// Only the whole word counts. Enter alone, or the end of input, is no.
pub fn agrees(question: &str) -> io::Result<bool> {
    let mut out = io::stderr();
    write!(out, "{question} Type yes to continue: ")?;
    out.flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim() == "yes")
}

/// A text a person is asked to approve, set off from the rest. What a terminal
/// would hide or obey is spelled out.
pub fn quote(text: &str) {
    for line in text.lines() {
        eprintln!("    {}", crate::decisions::body::visible(line));
    }
}
