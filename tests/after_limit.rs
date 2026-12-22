//! Going on after a usage limit, with a private daemon and something like an
//! agent at its prompt.
mod support;

use serde_json::json;
use std::{fs, path::Path};
use subline_terminal_proto::{self as wire, Act, Activity, Notice, Request, Teller, Told};
use support::*;

const ID: &str = "00000000-0000-4000-8000-000000000001";

fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_secs()
}

/// A session whose last turn ended at a limit that resets at `resets`.
fn limited(root: &Path, resets: u64) -> std::path::PathBuf {
    let program = root.join("claude");
    fs::write(&program, format!("#!/bin/bash\n{}", agent("a", false))).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    shell(root, "work", &[program.to_str().unwrap()]);
    until(|| root.join("up-a").exists());
    let folder = root.join("projects/-w");
    fs::create_dir_all(&folder).unwrap();
    let record = folder.join(format!("{ID}.jsonl"));
    let line = json!({"type": "assistant", "isApiErrorMessage": true, "error": "rate_limit",
        "quotaLimits": {"status": "rejected", "resetsAt": resets},
        "message": {"model": "<synthetic>"}});
    fs::write(&record, format!("{line}\n")).unwrap();
    let id = session(root, "work").id;
    let mut socket = connect(root);
    let resume = format!("claude --resume {ID}");
    let told = Told {
        by: Teller::Hook,
        agent: Some((Some(record.to_str().unwrap().into()), Some(resume))),
        ..Told::status(Some((Activity::Error, String::new())))
    };
    wire::write(&mut socket, &Request::numbered(id, Act::SetStatus(told))).unwrap();
    wire::write(&mut socket, &Request::List).unwrap();
    assert!(matches!(
        wire::read(&mut socket).unwrap(),
        Some(Notice::Sessions(_))
    ));
    until(|| session(root, "work").program.as_deref() == Some("claude"));
    record
}

/// The agent looks for the file after its next key.
fn end(root: &Path) {
    fs::write(root.join("done-a"), "").unwrap();
    let id = session(root, "work").id;
    let bytes = b"x".to_vec();
    let act = Act::Send { bytes, from: None };
    wire::write(&mut connect(root), &Request::numbered(id, act)).unwrap();
}

fn state(root: &Path) -> String {
    ok(root, &["continue"])
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn one_line_goes_in_once_after_the_reset() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    limited(root, now() - 400);
    let said = ok(root, &["continue", "on", "work"]);
    assert!(said.contains("Continue where you stopped"), "{said}");
    until(|| !typed(root, "a").is_empty());
    until(|| state(root).contains("continued"));
    // The record still ends with the limit, and nothing more may follow: the
    // helper has ended, and another window that looks starts none.
    let lock = fs::File::open(root.join("state/after-limit/helper.lock")).unwrap();
    until(|| lock.try_lock().is_ok());
    assert_eq!(typed(root, "a").len(), 1);
    end(root);
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn nothing_goes_in_before_the_reset_or_once_it_is_not_wanted() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    let record = limited(root, now() + 3600);
    assert_eq!(state(root), "", "off unless turned on");
    ok(root, &["continue", "on", "work"]);
    assert!(state(root).contains("continues"));
    // The user went on, so there is nothing to wait for.
    let text = fs::read_to_string(&record).unwrap();
    let went_on = json!({"type": "user", "message": {"content": "go on"}});
    fs::write(&record, format!("{text}{went_on}\n")).unwrap();
    until(|| state(root).contains("no limit was reached"));
    ok(root, &["continue", "off", "work"]);
    assert_eq!(state(root), "");
    assert!(typed(root, "a").is_empty());
    assert!(!cli(root, &["continue", "on", "other"]).status.success());
    // With the session its entry goes as well.
    ok(root, &["continue", "on", "work"]);
    end(root);
    until(|| state(root).is_empty());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_daemon_that_restarts_meanwhile_gets_the_line_once() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    // Due a few seconds from now, five minutes after the reset.
    limited(root, now() - 295);
    ok(root, &["continue", "on", "work"]);
    assert!(state(root).contains("continues"));
    hot_restart(root);
    until(|| state(root).contains("continued"));
    let lock = fs::File::open(root.join("state/after-limit/helper.lock")).unwrap();
    until(|| lock.try_lock().is_ok());
    assert_eq!(typed(root, "a").len(), 1);
    end(root);
}
