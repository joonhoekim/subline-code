//! Tell the user when an automation begins to fail and when it works again, with the terminal's own `push`
//! command where it has one. It sends the names and the result, never output.
use super::{runs::News, service, store::Store};
use std::{
    env,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// The terminal gives the user's own command 20 seconds.
const WAIT: Duration = Duration::from_secs(25);

fn program() -> PathBuf {
    const NAME: &str = "subline-terminal";
    env::current_exe()
        .map(|exe| exe.with_file_name(NAME))
        .ok()
        .filter(|path| path.is_file())
        .unwrap_or_else(|| NAME.into())
}

fn run(mut command: Command, args: &[&str], output: Stdio) -> Option<std::process::Child> {
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let end = Instant::now() + WAIT;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(20));
    }
    Some(child)
}

/// An older terminal would take the word for something else, so its help is
/// read first.
fn available() -> bool {
    use std::io::{Read, Seek};
    let Ok(mut file) = tempfile::tempfile() else {
        return false;
    };
    let Ok(copy) = file.try_clone() else {
        return false;
    };
    let mut text = String::new();
    run(Command::new(program()), &["--help"], copy.into()).is_some()
        && file.rewind().is_ok()
        && file.take(1024 * 1024).read_to_string(&mut text).is_ok()
        && text.lines().any(|line| {
            let line = line.trim_start();
            let line = line.strip_prefix("subline-terminal ").unwrap_or(line);
            line.starts_with("push ")
        })
}

/// Call this once a run has ended, whatever its result.
pub fn tell(store: &Store, name: &str, id: u64) {
    let how = match store.news(name, id) {
        Ok(Some(News::Fails(outcome))) => outcome.word(),
        Ok(Some(News::Works)) => "succeeded again",
        _ => return,
    };
    let text = format!("Run {id} {how}. See slc auto runs {name}");
    if !(available() && send(name, &text)) {
        // The next failure tries again.
        let _ = store.update(name, id, |r| r.told = false);
    }
}

fn send(name: &str, text: &str) -> bool {
    // It starts the daemon where none runs.
    let command = service::outside(program());
    let child = run(command, &["push", "--title", name, text], Stdio::null());
    // It has ended, and its result is kept.
    child.is_some_and(|mut c| c.wait().is_ok_and(|status| status.success()))
}
