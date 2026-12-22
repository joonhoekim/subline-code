//! The log of the workbench. A full-screen program has nowhere to print an
//! error, and a message in the status bar is gone with the next one.
use crate::{App, sessions::clean, tasks};
use std::path::{Path, PathBuf};
use subline_terminal_proto::log;

const NAME: &str = "slc.log";

fn path() -> anyhow::Result<PathBuf> {
    Ok(tasks::state_dir()?.join(NAME))
}

/// Write panics and what `note` is given to the state directory from here on.
pub fn start() {
    // The owner of a browser tab gets its directory from the worker.
    let owner = std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "__tab_owner");
    if !owner && let Ok(path) = path() {
        log::start(path);
    }
    // `slc … | head` closes the pipe before all is printed, which println!
    // answers with a panic. That is the end of the work and no failure.
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info.payload().downcast_ref::<String>();
        if said.is_some_and(|s| {
            s.starts_with("failed printing to stdout") && s.contains("(os error 32)")
        }) {
            // As a shell reports a program that ended by SIGPIPE.
            std::process::exit(141);
        }
        before(info);
    }));
}

/// The same with a state directory that is known.
pub fn start_in(dir: &Path) {
    log::start(dir.join(NAME));
}

/// Only for failures of the program itself. What the user is told about their
/// own input can quote it and stays on the screen.
pub fn note(what: &str, error: &str) {
    log::note(&format!("{what}: {}", unquoted(error)));
}

/// `error` without what it quotes. A damaged file of drafts or notes is
/// reported with the value that was found, which can be text of the user.
fn unquoted(error: &str) -> String {
    let quote = |c| matches!(c, '"' | '`');
    match (error.find(quote), error.rfind(quote)) {
        (Some(from), Some(to)) => format!("{}…{}", &error[..from], &error[to + 1..]),
        _ => error.into(),
    }
}

impl App {
    /// Tell the user what failed and keep it in the log.
    pub fn failed(&mut self, what: &str, error: &str) {
        note(what, error);
        self.error = Some(format!("{what} · {}", clean(error)));
    }
}

/// Print where the log is and its last lines.
pub fn show(count: usize) -> anyhow::Result<()> {
    let path = path()?;
    println!("{}", path.display());
    match log::tail(&path, count)? {
        None => println!("  no errors written"),
        Some(lines) => lines.iter().for_each(|line| println!("  {line}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::unquoted;

    #[test]
    fn a_damaged_file_is_logged_without_the_text_in_it() {
        let draft = r#"[{"root": "say \"hi\" secret", "at": 1, "message": ""}]"#;
        let error = serde_json::from_str::<Vec<crate::app::commit::drafts::Draft>>(draft);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("secret"), "{error}");
        let kept = unquoted(&error);
        assert!(!kept.contains("secret") && !kept.contains("hi"), "{kept}");
        assert!(
            kept.contains("invalid type") && kept.contains("line 1"),
            "{kept}"
        );
        assert_eq!(unquoted("No space left"), "No space left");
    }
}
