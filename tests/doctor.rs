//! What `slc doctor` and `slc skill` say about a machine.
mod support;

use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Output};
use support::*;

/// Programs that answer as the real ones do, before those of the machine.
fn program(root: &Path, name: &str, script: &str) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

fn slc(root: &Path, args: &[&str]) -> Output {
    let path = std::env::var("PATH").unwrap();
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("PATH", format!("{}:{path}", root.join("bin").display()))
        .args(args)
        .output()
        .unwrap()
}

fn doctor(root: &Path) -> (bool, Value) {
    let out = slc(root, &["doctor", "--json"]);
    let json = serde_json::from_slice(&out.stdout).unwrap();
    (out.status.success(), json)
}

fn named<'a>(all: &'a Value, name: &str) -> &'a Value {
    let mut checks = all["checks"].as_array().unwrap().iter();
    checks.find(|c| c["name"] == name).unwrap()
}

const TERMINAL: &str = r#"case "$*" in
--version) echo "subline-terminal 9 (protocol 1, subline-terminald build 1-1.0)" ;;
"hook claude --check") echo "/x/settings.json: hook claude is not set for Stop (subline-terminal hook claude --install adds it)"; exit 1 ;;
"hook "*) echo "set" ;;
"skill check") echo "/x/subline-terminal/SKILL.md: differs from this version's (subline-terminal skill update replaces it)"; echo "- /old"; exit 1 ;;
"config get push.command") echo 'send --token hush {text}' ;;
"config get "*) echo '"waiting"' ;;
esac"#;

#[test]
fn each_problem_is_named_with_the_command_that_puts_it_right() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    program(root, "subline-terminal", TERMINAL);
    program(root, "claude", "echo '1.2.3 (Claude Code)'");
    let state = root.join("state");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
    let (fine, all) = doctor(root);
    assert!(!fine);
    let terminal = named(&all, "subline-terminal");
    assert_eq!(terminal["state"], "problem");
    assert!(terminal["text"].as_str().unwrap().contains("slc speaks"));
    assert_eq!(named(&all, "Claude Code")["text"], "1.2.3 (Claude Code)");
    let hook = named(&all, "Claude Code hook");
    assert_eq!(hook["command"], "subline-terminal hook claude --install");
    let text = hook["text"].as_str().unwrap();
    assert!(text.contains("Not set for 1 event"), "{text}");
    let folder = named(&all, "state folder");
    let expected = format!("chmod 700 {}", state.display());
    assert_eq!(folder["command"], expected.as_str());
    assert_eq!(named(&all, "daemon")["state"], "note");
    let push = named(&all, "push");
    assert!(push["state"] == "ok" && !all.to_string().contains("hush"));
    assert!(!root.join("daemon.sock").exists(), "looking starts nothing");
    assert!(!root.join("config").exists() && !root.join(".agents").exists());
}

#[test]
fn a_skill_from_another_version_is_named_and_replaced_on_request() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    fs::create_dir(root.join(".claude")).unwrap();
    let main = root.join(".claude/skills/subline-code/SKILL.md");
    let look = ok(root, &["skill", "install", "--dry-run"]);
    assert!(
        look.contains(".claude/skills/subline-code/SKILL.md"),
        "{look}"
    );
    assert!(!main.exists());
    ok(root, &["skill", "install"]);
    let ours = fs::read_to_string(&main).unwrap();
    assert_eq!(ours.trim_end(), ok(root, &["skill"]));
    ok(root, &["skill", "check"]);
    fs::write(&main, format!("{ours}An old line\n")).unwrap();
    let out = slc(root, &["skill", "check"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        !out.status.success() && text.contains("- An old line"),
        "{text}"
    );
    let (_, all) = doctor(root);
    let mut checks = all["checks"].as_array().unwrap().iter();
    assert!(checks.any(|c| c["command"] == "slc skill update"));
    let told = slc(root, &["skill", "update"]);
    let told = String::from_utf8(told.stderr).unwrap();
    assert!(told.contains("SKILL.md.before-subline-code"), "{told}");
    assert_eq!(fs::read_to_string(&main).unwrap(), ours);
}
