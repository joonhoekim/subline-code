//! The log of a workbench whose settings cannot be read, and `slc logs`.
use std::{
    fs::File,
    os::fd::FromRawFd,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_subline-code"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", root.join("daemon.sock"))
        .current_dir(root)
        .stdin(Stdio::null())
        .args(args);
    command
}

fn slc(root: &Path, args: &[&str]) -> Output {
    command(root, args).output().unwrap()
}

/// The two ends of a terminal.
fn terminal() -> (File, File) {
    let (mut ours, mut theirs) = (0, 0);
    let size = nix::libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let none = std::ptr::null_mut();
    // SAFETY: openpty fills the two descriptors, which are owned from here on.
    unsafe {
        let made = nix::libc::openpty(
            &mut ours,
            &mut theirs,
            none,
            none.cast(),
            &raw const size as _,
        );
        assert_eq!(made, 0);
        (File::from_raw_fd(ours), File::from_raw_fd(theirs))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn failures_are_kept_in_a_private_file_and_shown() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let none = slc(root, &["logs"]);
    assert!(none.status.success() && text(&none.stdout).contains("no errors written"));
    // A mistake in a command is for whoever typed it.
    assert!(!slc(root, &["logs", "a prompt"]).status.success());
    assert!(!root.join("state").exists());
    std::fs::create_dir_all(root.join("config/slc")).unwrap();
    std::fs::write(root.join("config/slc/settings.json"), "{").unwrap();
    let (_ours, theirs) = terminal();
    let mut workbench = command(root, &["."])
        .env("TERM", "xterm-256color")
        .stdin(theirs.try_clone().unwrap())
        .stdout(theirs.try_clone().unwrap())
        .stderr(theirs)
        .spawn()
        .unwrap();
    let file = root.join("state/slc.log");
    let start = Instant::now();
    while !file.exists() && start.elapsed() < Duration::from_secs(60) {
        thread::sleep(Duration::from_millis(10));
    }
    workbench.kill().unwrap();
    workbench.wait().unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let shown = text(&slc(root, &["logs", "-n", "5"]).stdout);
    assert!(shown.starts_with(file.to_str().unwrap()), "{shown}");
    assert!(shown.contains("Settings: "), "{shown}");
    assert!(text(&slc(root, &["logs", "--help"]).stdout).contains("never written"));
}

#[test]
fn a_reader_that_leaves_early_is_no_crash() {
    let temp = tempfile::tempdir().unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut command = command(temp.path(), &["--help"]);
    let output = command.stdout(writer).stderr(Stdio::piped()).output();
    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(141));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!temp.path().join("state/slc.log").exists());
}
