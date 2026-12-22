//! Handing an issue to an agent, from the page of the issue to the agent that
//! starts in the new worktree. The service and the agent are stand-ins.
mod support;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use subline_terminal_proto::{self as wire, Act, Notice, Request};
use support::*;

/// What the session shows.
fn screen(root: &Path, name: &str) -> String {
    let id = session(root, name).id;
    let mut socket = connect(root);
    let peek = Act::Peek {
        rows: 60,
        offset: 0,
    };
    wire::write(&mut socket, &Request::numbered(id, peek)).unwrap();
    match wire::read(&mut socket).unwrap() {
        Some(Notice::Peek { screen, .. }) => {
            screen.map(|s| s.text().join("\n")).unwrap_or_default()
        }
        other => panic!("expected a screen, got {other:?}"),
    }
}

fn shows(root: &Path, part: &str) {
    until(|| screen(root, "desk").contains(part));
}

fn press(root: &Path, keys: &str) {
    let id = session(root, "desk").id;
    let mut socket = connect(root);
    let act = Act::Send {
        bytes: keys.into(),
        from: None,
    };
    wire::write(&mut socket, &Request::numbered(id, act)).unwrap();
    wire::write(&mut socket, &Request::List).unwrap();
    wire::read::<Notice>(&mut socket).unwrap();
}

fn program(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run a command from the jump list of the window.
fn jump(root: &Path, name: &str) {
    press(root, "\x1b[24~");
    shows(root, "Jump to");
    press(root, name);
    shows(root, &format!("› {name}"));
    press(root, "\r");
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn an_issue_becomes_a_worktree_with_an_agent_that_asks() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    let issue = json!({"__typename": "Issue", "number": 12, "title": "Crash", "state": "OPEN",
        "url": "https://github.com/o/r/issues/12", "updatedAt": "2026-12-22T09:24:02Z",
        "author": {"login": "eve"}, "body": "PRIVATE WORDS", "comments": []});
    let whole = json!({"data": {"repository": {"nameWithOwner": "o/r", "parent": null, "n": {
        "__typename": "Issue", "number": 12, "title": "Crash", "state": "OPEN",
        "url": "https://github.com/o/r/issues/12", "updatedAt": "2026-12-22T09:24:02Z",
        "author": {"login": "eve"}}}}});
    fs::write(root.join("issue"), issue.to_string()).unwrap();
    fs::write(root.join("issues"), format!("[{issue}]")).unwrap();
    fs::write(root.join("whole"), whole.to_string()).unwrap();
    let here = root.display();
    let gh = format!(
        "case \"$*\" in 'issue list'*) cat '{here}/issues';; 'issue view'*) cat '{here}/issue';; \
         *) cat '{here}/whole';; esac"
    );
    program(&root.join("bin/gh"), &gh);
    let agent = format!(
        "{{ pwd; for a; do printf '[%s]\\n' \"$a\"; done; }} > '{here}/part'; \
         mv '{here}/part' '{here}/started'; exec sleep 600"
    );
    program(&root.join("bin/claude"), &agent);
    // The user lets it do everything in other sessions.
    fs::create_dir_all(root.join("config/slc")).unwrap();
    let skip = "[agents.claude]\npermissions = \"skip\"\n";
    fs::write(root.join("config/slc/defaults.toml"), skip).unwrap();
    let git = |args: &[&str]| {
        let mut command = isolated(root, "git");
        let names = [
            "-C",
            "repo",
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.org",
        ];
        let status = command.args(names).args(args).status().unwrap();
        assert!(status.success(), "{args:?}");
    };
    fs::create_dir(root.join("repo")).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "commit",
        "-q",
        "--no-gpg-sign",
        "--allow-empty",
        "-m",
        "One",
    ]);
    git(&["remote", "add", "origin", "https://github.com/o/r.git"]);
    let _daemon = daemon(root);
    let window = format!(
        "PATH='{here}/bin':$PATH exec '{}' '{here}/repo'",
        env!("CARGO_BIN_EXE_subline-code")
    );
    shell(root, "desk", &["sh", "-c", &window]);
    shows(root, "Jump");
    jump(root, "Issues");
    shows(root, "#12");
    press(root, "\r");
    shows(root, "PRIVATE WORDS");
    until(|| {
        // The agents of the machine are looked up on the side.
        screen(root, "desk").contains("Hand to an agent")
    });
    jump(root, "Hand the issue to an agent");
    shows(root, "issues/12");
    press(root, "\x13");
    shows(root, "12-crash");
    press(root, "\r");
    until(|| root.join("started").exists());
    let started = fs::read_to_string(root.join("started")).unwrap();
    let first: Vec<_> = started.lines().take(3).collect();
    let folder = root.join("repo-12-crash").display().to_string();
    assert_eq!(first, [&*folder, "[--permission-mode=manual]", "[--]"]);
    assert!(
        started.contains("https://github.com/o/r/issues/12"),
        "{started}"
    );
    assert!(
        !started.contains("PRIVATE"),
        "arguments are public: {started}"
    );
    let branch = Command::new("git")
        .args(["-C", &folder, "branch", "--show-current"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&branch.stdout), "12-crash\n");
}
