use crate::include::Progress;
use std::{
    cell::RefCell,
    io::{self, ErrorKind, Read, Seek},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

/// Git removes what it began on SIGTERM. Then it is killed.
const PATIENCE: Duration = Duration::from_secs(5);

thread_local! {
    static STOPPER: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

/// While `work` runs on this thread, cancelling `progress` ends the Git
/// command it waits for, with the hooks and filters that Git started.
pub(crate) fn stoppable<T>(progress: &Arc<Progress>, work: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            STOPPER.set(None);
        }
    }
    STOPPER.set(Some(progress.clone()));
    let _reset = Reset;
    work()
}

fn output(cmd: &mut Command) -> io::Result<Output> {
    let Some(progress) = STOPPER.with_borrow(Clone::clone) else {
        return cmd.output();
    };
    let stopped = || progress.cancel.load(Relaxed);
    if stopped() {
        return Err(io::Error::other("stopped"));
    }
    // Files, because a hook can leave a program behind that keeps a pipe open.
    let mut files = [tempfile::tempfile()?, tempfile::tempfile()?];
    let mut child = cmd
        .process_group(0)
        .stdout(files[0].try_clone()?)
        .stderr(files[1].try_clone()?)
        .spawn()?;
    // SAFETY: the child leads its own group and is not reaped yet.
    let signal = |which| unsafe { nix::libc::killpg(child.id() as i32, which) };
    let mut pause = Duration::from_millis(1);
    let mut kill: Option<Instant> = None;
    let status = loop {
        // Not reaped here, so that the group stays this child's.
        if ended(child.id())? {
            if kill.is_some() {
                // What did not listen goes with it.
                signal(nix::libc::SIGKILL);
            }
            break child.wait()?;
        }
        if kill.is_none() && stopped() {
            signal(nix::libc::SIGTERM);
            kill = Some(Instant::now() + PATIENCE);
        } else if kill.is_some_and(|at| Instant::now() >= at) {
            signal(nix::libc::SIGKILL);
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    if kill.is_some() {
        return Err(io::Error::other("stopped"));
    }
    let mut texts = [vec![], vec![]];
    for (file, text) in files.iter_mut().zip(&mut texts) {
        file.rewind()?;
        file.read_to_end(text)?;
    }
    let [stdout, stderr] = texts;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Whether a child of this process ended. It stays to be waited for.
fn ended(pid: u32) -> io::Result<bool> {
    use nix::libc;
    // SAFETY: `info` is plain data that the call fills in.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if libc::waitid(libc::P_PID, pid, &mut info, flags) != 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                ErrorKind::Interrupted => Ok(false),
                _ => Err(error),
            };
        }
        Ok(info.si_pid() != 0)
    }
}

/// Git in a checkout, without a prompt and without the caller's own overrides.
pub(crate) fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    // Ignore inherited repository, index and command-line config overrides.
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

pub(crate) fn run(cmd: &mut Command) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&bytes(cmd)?).trim().to_owned())
}

/// The output as it is, for paths.
pub(crate) fn bytes(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = output(cmd).map_err(|e| format!("Could not run git: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(if msg.trim().is_empty() {
            format!("git exited with {}", out.status)
        } else {
            msg.trim().replace(char::is_control, " ")
        });
    }
    Ok(out.stdout)
}

pub fn create(
    root: &Path,
    branch: &str,
    base: Option<&str>,
    target: &Path,
) -> Result<PathBuf, String> {
    if !root.join(".git").exists() {
        return Err(format!("Not a Git checkout: {}", root.display()));
    }
    if !target.is_absolute() || target.file_name().is_none() {
        return Err("Choose an absolute path for a new folder".into());
    }
    match target.symlink_metadata() {
        Ok(_) => return Err(format!("Target already exists: {}", target.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Cannot inspect {}: {e}", target.display())),
    }
    // --branch expands previous-checkout expressions such as @{-1}.
    if branch.contains("@{") || branch.starts_with('-') || branch.is_empty() {
        return Err("Enter a valid local branch name".into());
    }
    run(git(root).args(["check-ref-format", "--branch", branch]))?;

    let mut add = git(root);
    add.args(["worktree", "add", "--quiet", "--no-guess-remote"]);
    if let Some(base) = base {
        if base.trim().is_empty() || base.starts_with('-') {
            return Err("Enter a starting commit, branch or tag".into());
        }
        let commit = run(git(root).args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ]))
        .map_err(|e| format!("Cannot resolve starting commit {base:?}: {e}"))?;
        add.args(["-b", branch, "--"]).arg(target).arg(commit);
        run(&mut add)?;
        crate::changes::base::remember(root, branch, base);
    } else {
        run(git(root).args([
            "show-ref",
            "--verify",
            "--",
            &format!("refs/heads/{branch}"),
        ]))
        .map_err(|e| format!("Cannot find local branch {branch:?}: {e}"))?;
        add.arg("--").arg(target).arg(branch);
        run(&mut add)?;
    }
    Ok(target.canonicalize().unwrap_or_else(|_| target.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn commit(root: &Path) {
        run(git(root).args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            "test",
        ]))
        .unwrap();
    }

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).unwrap();
        run(git(&root).args(["init", "-b", "main"])).unwrap();
        commit(&root);
        (temp, root)
    }

    #[test]
    fn starts_at_the_requested_commit_without_resetting_an_existing_branch() {
        let (temp, root) = repo();
        let target = temp.path().join("older");
        let head = |dir: &Path| run(git(dir).args(["rev-parse", "HEAD"])).unwrap();
        let initial = head(&root);
        commit(&root);
        run(git(&root).args(["branch", "existing"])).unwrap();
        assert!(create(&root, "existing", Some("HEAD~1"), &target).is_err());
        assert_eq!(
            run(git(&root).args(["rev-parse", "existing"])).unwrap(),
            head(&root)
        );
        create(&root, "older", Some("HEAD~1"), &target).unwrap();
        assert_eq!(head(&target), initial);
    }

    #[test]
    fn creates_at_head_then_attaches_a_local_branch_from_a_linked_checkout() {
        let (temp, root) = repo();
        let first = temp.path().canonicalize().unwrap().join("new tree");
        let second = temp.path().canonicalize().unwrap().join("other");
        run(git(&root).args(["branch", "existing"])).unwrap();
        let current = |dir: &Path| run(git(dir).args(["branch", "--show-current"])).unwrap();
        assert_eq!(
            create(&root, "topic/new", Some("HEAD"), &first).unwrap(),
            first
        );
        assert_eq!(create(&first, "existing", None, &second).unwrap(), second);
        assert_eq!(current(&root), "main");
        assert_eq!(current(&first), "topic/new");
        assert_eq!(current(&second), "existing");
    }

    #[test]
    fn rejects_unsafe_inputs_without_creating_a_branch_or_folder() {
        let (temp, root) = repo();
        let target = temp.path().join("tree");
        run(git(&root).args(["update-ref", "refs/remotes/origin/topic", "HEAD"])).unwrap();
        for (branch, base) in [
            ("topic", None),
            ("main", None),
            ("main", Some("HEAD")),
            ("-B", Some("HEAD")),
            ("@{-1}", Some("HEAD")),
            ("bad..name", Some("HEAD")),
            ("topic", Some("--force")),
            ("topic", Some("missing")),
            ("topic", Some("HEAD^{tree}")),
        ] {
            assert!(
                create(&root, branch, base, &target).is_err(),
                "{branch} {base:?}"
            );
            assert!(!target.exists());
        }
        assert!(create(&root, "topic", Some("HEAD"), Path::new("relative")).is_err());
        let link = temp.path().join("dangling");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(create(&root, "topic", Some("HEAD"), &link).is_err());
        assert!(link.is_symlink());
        fs::create_dir(&target).unwrap();
        assert!(create(&root, "topic", Some("HEAD"), &target).is_err());
        assert_eq!(target.read_dir().unwrap().count(), 0);
        assert_eq!(
            run(git(&root).args(["branch", "--format=%(refname:short)"])).unwrap(),
            "main"
        );
    }
}
