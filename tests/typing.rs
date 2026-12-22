//! Text for an agent reaches no shell that is in front instead of it.
mod support;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
use subline_terminal_proto::{self as wire, Request};
use support::*;

/// The agent of the other tests as a program with the name of one. It tells
/// nothing about itself, and a shell goes on in its place.
fn wrapped(root: &Path) -> String {
    let path = root.join("bin/claude");
    fs::create_dir(root.join("bin")).unwrap();
    let script = format!(
        "#!/bin/sh\n{}\nstty sane; echo; {SHELL}\n",
        agent("one", false)
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_owned()
}

/// A shell at a prompt that looks like the one of an agent.
const SHELL: &str = "PS1='> ' exec sh -i";

/// One open note whose text a shell would run.
fn note(root: &Path) {
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(root)
        .status();
    assert!(git.unwrap().success());
    fs::write(root.join("a.txt"), "one\n").unwrap();
    // A first change creates the private folder.
    ok(root, &["notes", "clear", "--all"]);
    let folder = fs::read_dir(root.join("state/notes")).unwrap().next();
    let book = serde_json::json!({
        "root": root, "last": 1,
        "notes": [{
            "id": 1, "path": "a.txt", "side": "new", "line": 1, "code": ["one"],
            "text": "Why?\ntouch RAN", "created": 1
        }]
    });
    let file = folder.unwrap().unwrap().path().join("notes.json");
    fs::write(&file, book.to_string()).unwrap();
    fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
}

/// Ends the agent and waits for the shell.
fn end(root: &Path, session: &str) {
    fs::write(root.join("done-one"), "").unwrap();
    // The agent looks for the file after each key.
    let mut keys = person(root, session);
    wire::write(&mut keys, &Request::Input(b"\r".to_vec())).unwrap();
    // The shell is there once it shows a prompt of its own.
    until(|| {
        let pid = support::session(root, session).pid.unwrap();
        let front = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let front = front.rsplit_once(')').unwrap().1;
        let front = front.split_whitespace().nth(5).unwrap().to_owned();
        fs::read(format!("/proc/{front}/cmdline")).is_ok_and(|args| args == b"sh\0-i\0")
    });
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_note_reaches_an_agent_without_a_hook_and_not_the_shell_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    note(root);
    let program = wrapped(root);
    shell(root, "work", &[&program]);
    until(|| root.join("up-one").exists());
    ok(root, &["notes", "send", "1", "--to", "work"]);
    let got = || fs::read_to_string(root.join("typed-one")).unwrap_or_default();
    until(|| got().contains("touch RAN"));

    end(root, "work");
    let sent = cli(root, &["notes", "send", "1", "--to", "work"]);
    let error = String::from_utf8_lossy(&sent.stderr).into_owned();
    assert!(!sent.status.success(), "a shell got the text and Enter");
    assert!(error.contains("runs no coding agent"), "{error}");
    // Without Enter the user looks at it first.
    ok(root, &["notes", "send", "1", "--to", "work", "--no-enter"]);
    assert!(!root.join("RAN").exists());
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_line_for_a_worker_is_not_typed_into_the_shell_after_its_agent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let program = wrapped(root);
    let task = ok(root, &["task", "new", "build it"]);
    let run = ok(root, &["task", "start", &task, "--", &program]);
    let name = format!("slc-worker-{run}");
    until(|| root.join("up-one").exists());
    let tell = |text: &str| {
        let told = cli(root, &["task", "tell", &run, text]);
        String::from_utf8_lossy(&told.stderr).into_owned()
    };
    let told = tell("first");
    assert!(told.contains("points"), "{told}");
    let got = || fs::read_to_string(root.join("typed-one")).unwrap_or_default();
    until(|| got().contains("The lead sent an instruction"));

    end(root, &name);
    let told = tell("second");
    assert!(told.contains("not in front"), "{told}");
}
