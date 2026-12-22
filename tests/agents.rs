//! How an agent starts, from the files to the arguments of the program.
mod support;

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Output};
use support::*;

/// A program that writes down what it got, in place of a real agent.
fn agent(root: &Path, name: &str, script: &str) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn slc(root: &Path, args: &[&str]) -> Output {
    let path = std::env::var("PATH").unwrap();
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("PATH", format!("{}:{path}", root.join("bin").display()))
        .args(args)
        .output()
        .unwrap()
}

fn done(root: &Path, args: &[&str]) -> String {
    let out = slc(root, args);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?} {error}");
    String::from_utf8(out.stdout).unwrap()
}

fn refused(root: &Path, args: &[&str]) -> String {
    let out = slc(root, args);
    assert!(!out.status.success(), "{args:?}");
    String::from_utf8(out.stderr).unwrap()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn defaults_reach_the_program_and_a_choice_wins_over_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    let log = root.join("log");
    let script = format!(
        "printf '%s|' \"$KIND\" \"$@\" > {0}.new; mv {0}.new {0}; exec sleep 60",
        log.display()
    );
    agent(root, "claude", &script);
    done(root, &["agent", "set", "claude", "model", "one"]);
    done(root, &["agent", "set", "claude", "permissions", "plan"]);
    done(root, &["agent", "set", "claude", "env.KIND", "mine"]);
    done(
        root,
        &["agent", "set", "claude", "effort", "low", "--project"],
    );
    let started = |args: &[&str], expected: &str| {
        let _ = fs::remove_file(&log);
        done(root, args);
        until(|| log.exists());
        assert_eq!(fs::read_to_string(&log).unwrap(), expected);
    };
    started(
        &["agent", "start", "claude", "--prompt", "fix it"],
        "mine|--model=one|--effort=low|--permission-mode=plan|--|fix it|",
    );
    started(
        &[
            "agent",
            "start",
            "claude",
            "--model",
            "two",
            "--permissions",
            "",
            "--arg",
            "-v",
        ],
        "mine|--model=two|--effort=low|-v|",
    );
    let shown = done(root, &["agent", "defaults", "claude"]);
    assert!(shown.contains("effort       low  (project)"), "{shown}");
    assert!(shown.contains("NEVER ASKS PERMISSION"), "{shown}");
    done(root, &["agent", "unset", "claude", "effort", "--project"]);
    let shown = done(root, &["agent", "defaults", "--json"]);
    assert!(
        shown.contains("\"one\"") && !shown.contains("\"project\""),
        "{shown}"
    );
}

#[test]
fn a_shared_file_and_a_wrong_value_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    for (args, reason) in [
        (
            &["claude", "permissions", "skip", "--shared"][..],
            "only model and effort",
        ),
        (&["claude", "permissions", "sometimes"], "one of plan, ask"),
        (&["aider", "model", "x"], "Use args"),
        (&["nobody", "model", "x"], "Unknown agent"),
        (&["claude", "colour", "x"], "Unknown option"),
    ] {
        let error = refused(root, &[&["agent", "set"], args].concat());
        assert!(error.contains(reason), "{error}");
    }
    assert!(!root.join(".slc.toml").exists());
    done(root, &["agent", "set", "claude", "model", "x", "--shared"]);
    assert!(root.join(".slc.toml").exists());
}

#[test]
fn the_models_come_from_the_program() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    agent(
        root,
        "opencode",
        "[ \"$*\" = models ] && printf 'x/one\\nx/two\\n'",
    );
    let models = done(root, &["agent", "models", "opencode"]);
    assert_eq!(models, "x/one\nx/two\n");
    let error = refused(root, &["agent", "models", "claude"]);
    assert!(error.contains("no command that lists"), "{error}");
}

#[test]
fn values_of_variables_are_shown_only_on_request() {
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().canonicalize().unwrap();
    done(root, &["agent", "set", "claude", "env.API_KEY", "hush-1"]);
    done(root, &["agent", "set", "claude", "model", "opus"]);
    for (args, names, value) in [
        (&["agent", "defaults", "claude"][..], "API_KEY", "opus"),
        (&["agent", "defaults", "--json"], "\"hidden\": true", "opus"),
    ] {
        let shown = done(root, args);
        assert!(
            shown.contains(names) && shown.contains("env.API_KEY") && shown.contains(value),
            "{shown}"
        );
        assert!(!shown.contains("hush"), "{shown}");
        let shown = done(root, &[args, &["--show-values"]].concat());
        assert!(
            shown.contains("hush-1") && !shown.contains("hidden"),
            "{shown}"
        );
    }
}
