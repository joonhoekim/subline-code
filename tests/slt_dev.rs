//! Which daemon the development launcher uses, with programs that only say what
//! they were asked.
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

/// A `subline-terminal` of `protocol` that finds `running` when asked for the daemon.
fn terminal(dir: &Path, protocol: u32, running: &str) {
    fs::create_dir_all(dir).unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         --version) echo 'subline-terminal 0.2.0 (protocol {protocol}, subline-terminald build 1-1.0)';;\n\
         'daemon status') echo '{running}'; exit 11;;\n\
         *) echo \"opened [$*] with ${{SUBLINE_TERMINALD:-its own}}\";;\n\
         esac\n"
    );
    for name in ["subline-terminal", "subline-terminald"] {
        let path = dir.join(name);
        fs::write(&path, &script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The exit code and both outputs of the launcher with `args`.
fn launch(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tools/slt-dev.sh");
    let out = Command::new("bash")
        .args([
            "-c",
            "client=$1; script=$2; shift 2; . \"$script\"",
            "slt-dev",
        ])
        .arg(dir.join("dev/subline-terminal"))
        .arg(script)
        .args(args)
        .env("SLT_SYSTEM", dir.join("system"))
        .env_remove("SUBLINE_TERMINALD")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8(text).unwrap())
}

#[test]
fn builds_of_one_protocol_share_the_system_daemon() {
    let dir = tempfile::tempdir().unwrap();
    terminal(&dir.path().join("system"), 48, "");
    terminal(&dir.path().join("dev"), 48, "restartable protocol=48 pid=1");
    let system = dir.path().join("system/subline-terminald");
    let opened = format!("opened [] with {}\n", system.display());
    assert_eq!(launch(dir.path(), &[]), (Some(0), opened));
}

#[test]
fn a_running_daemon_of_another_protocol_is_replaced_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    terminal(&dir.path().join("system"), 42, "");
    terminal(&dir.path().join("dev"), 48, "restartable protocol=42 pid=1");
    let (code, text) = launch(dir.path(), &["attach", "x"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(!text.contains("opened"), "{text}");
    for part in ["protocol 42 and this build 48", "slt-dev daemon restart"] {
        assert!(text.contains(part), "{text}");
    }
    let asked = launch(dir.path(), &["daemon", "restart"]);
    let restarted = "opened [daemon restart] with its own\n".to_owned();
    assert_eq!(asked, (Some(0), restarted));
}

#[test]
fn a_daemon_that_came_from_this_build_is_used_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    terminal(&dir.path().join("system"), 42, "");
    for running in [
        "none",
        "same protocol=48 pid=1",
        "restartable protocol=48 pid=1",
    ] {
        terminal(&dir.path().join("dev"), 48, running);
        let opened = (Some(0), "opened [] with its own\n".to_owned());
        assert_eq!(launch(dir.path(), &[]), opened, "{running}");
    }
}
