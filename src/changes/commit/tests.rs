use super::*;
use crate::{changes::Report, testing::git};
use std::os::unix::fs::PermissionsExt;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(&root, &["config", key, value]);
    }
    Fixture { _temp: temp, root }
}

impl Fixture {
    fn stage(&self, name: &str, text: &str) {
        fs::write(self.root.join(name), text).unwrap();
        git(&self.root, &["add", "--", name]);
    }

    fn hook(&self, name: &str, script: &str) {
        let hooks = self.root.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        let path = hooks.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn order(&self, message: &str, amend: bool) -> Order {
        Order {
            repo: Report::default().repo(&self.root, None),
            message: message.into(),
            amend,
            print: inspect(&self.root, None, amend).unwrap().print,
        }
    }

    fn commit(&self, message: &str) -> End {
        end(&Run::start(self.order(message, false)))
    }

    fn git(&self, args: &[&str]) -> String {
        text(repo::read(&self.root, args).unwrap())
    }

    fn no_leftovers(&self) {
        let names = fs::read_dir(self.root.join(".git")).unwrap();
        let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
        let left: Vec<_> = names
            .filter(|n| n.starts_with("slc-") || n.ends_with(".lock"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

fn until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

fn end(run: &Run) -> End {
    run.end.recv_timeout(Duration::from_secs(20)).unwrap()
}

#[test]
fn the_first_commit_records_the_message_exactly_and_names_its_hash() {
    let f = fixture();
    f.stage("file", "text");
    let shown = inspect(&f.root, None, false).unwrap();
    assert_eq!((shown.head, shown.last), (None, None));
    assert_eq!(shown.branch.as_deref(), Some("main"));
    git(&f.root, &["config", "commit.cleanup", "strip"]);
    let End::Done {
        short,
        subject,
        note,
    } = f.commit("제목 -m\n\n#12 stays\n")
    else {
        panic!("not committed");
    };
    assert_eq!((subject.as_str(), note), ("제목 -m", None));
    assert_eq!(short, f.git(&["rev-parse", "--short", "HEAD"]));
    assert_eq!(
        f.git(&["show", "-s", "--format=%B"]),
        "제목 -m\n\n#12 stays"
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    f.no_leftovers();
}

#[test]
fn files_staged_after_the_list_was_shown_are_reported_instead_of_committed() {
    let f = fixture();
    f.stage("mine", "1");
    let old = inspect(&f.root, None, false).unwrap();
    let order = f.order("message", false);
    f.stage("mine", "2");
    f.stage("agent", "1");
    let End::Changed(new) = end(&Run::start(order)) else {
        panic!("committed");
    };
    assert_eq!(
        difference(&old, &new),
        "added agent, other contents in mine"
    );
    assert!(repo::read(&f.root, &["rev-parse", "HEAD"]).is_err());
}

#[test]
fn staging_while_a_hook_runs_waits_for_the_next_commit() {
    let f = fixture();
    f.stage("mine", "text");
    f.stage("format", "raw");
    f.stage("both", "raw");
    f.hook(
        "pre-commit",
        "echo checking; touch started; while [ ! -e go ]; do sleep 0.02; done; \
         echo nice > format; echo nice > both; git add format both",
    );
    let run = Run::start(f.order("one", false));
    until(|| f.root.join("started").exists());
    until(|| run.output.lock().unwrap().lines() == ["checking"]);
    f.stage("agent", "text");
    f.stage("both", "agent's");
    fs::write(f.root.join("go"), "").unwrap();
    assert!(matches!(end(&run), End::Done { note: None, .. }));
    let names = f.git(&["ls-tree", "--name-only", "HEAD"]);
    assert_eq!(names, "both\nformat\nmine");
    assert_eq!(f.git(&["show", "HEAD:format"]), "nice");
    // The index has the hook's version, and what the agent staged since.
    let staged = f.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "agent\nboth");
    assert_eq!(f.git(&["show", ":both"]), "agent's");
    f.no_leftovers();
}

#[test]
fn a_failing_hook_keeps_its_whole_output_and_has_no_terminal() {
    let f = fixture();
    f.stage("file", "text");
    f.hook(
        "pre-commit",
        "if (: </dev/tty) 2>/dev/null; then echo terminal; fi; echo $GIT_TERMINAL_PROMPT; \
         for i in 1 2 3; do echo line $i >&2; done; exit 1",
    );
    let run = Run::start(f.order("one", false));
    assert_eq!(
        end(&run),
        End::Failed("Failed with status 1. Nothing was committed.".into())
    );
    let lines = run.output.lock().unwrap().lines();
    assert_eq!(lines, ["0", "line 1", "line 2", "line 3"]);
    assert_eq!(f.git(&["diff", "--cached", "--name-only"]), "file");
    f.no_leftovers();
}

#[test]
fn stopping_ends_the_hook_and_what_it_started() {
    let f = fixture();
    f.stage("file", "text");
    f.hook(
        "pre-commit",
        "trap '' TERM; sleep 300 & echo $! > pid; wait; sleep 300",
    );
    let run = Run::start(f.order("one", false));
    let pid = f.root.join("pid");
    until(|| fs::read_to_string(&pid).is_ok_and(|s| s.ends_with('\n')));
    run.stop();
    assert_eq!(end(&run), End::Stopped);
    let pid: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    until(|| unsafe { nix::libc::kill(pid, 0) } == -1);
    assert!(repo::read(&f.root, &["rev-parse", "HEAD"]).is_err());
    f.no_leftovers();
}

#[test]
fn stopping_a_hook_that_runs_after_the_commit_still_reports_the_commit() {
    let f = fixture();
    f.stage("file", "text");
    f.hook("post-commit", "touch made; sleep 300");
    let run = Run::start(f.order("one", false));
    until(|| f.root.join("made").exists());
    run.stop();
    assert!(matches!(end(&run), End::Done { .. }));
}

#[test]
fn an_amend_shows_the_old_message_and_whether_the_commit_is_published() {
    let f = fixture();
    f.stage("file", "text");
    f.commit("subject\n\nbody");
    let last = |f: &Fixture| inspect(&f.root, None, true).unwrap().last.unwrap();
    assert_eq!(last(&f).message, "subject\n\nbody");
    assert_eq!(last(&f).published, None);
    git(&f.root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert_eq!(last(&f).published.as_deref(), Some("origin/main"));
    f.stage("more", "text");
    assert!(matches!(
        end(&Run::start(f.order("better", true))),
        End::Done { .. }
    ));
    assert_eq!(f.git(&["log", "--format=%s"]), "better");
    assert_eq!(last(&f).published, None);
    git(&f.root, &["checkout", "-q", "--detach"]);
    assert_eq!(inspect(&f.root, None, false).unwrap().branch, None);
}

#[test]
fn a_merge_offers_its_message_and_waits_for_conflicts() {
    let f = fixture();
    f.stage("file", "base");
    f.commit("base");
    git(&f.root, &["checkout", "-q", "-b", "side"]);
    f.stage("file", "side");
    f.commit("side");
    git(&f.root, &["checkout", "-q", "main"]);
    f.stage("file", "main");
    f.commit("main");
    let merge = repo::command(&f.root).args(["merge", "side"]).output();
    assert!(!merge.unwrap().status.success());
    let shown = inspect(&f.root, None, false).unwrap();
    assert_eq!((shown.state, shown.conflicts), (State::Merge, 1));
    assert_eq!(shown.prepared.as_deref(), Some("Merge branch 'side'"));
    assert!(shown.staged.is_empty());
    assert!(matches!(f.commit("no"), End::Changed(_)));
    // Resolved to our own version, so nothing differs from HEAD.
    f.stage("file", "main");
    assert!(matches!(f.commit("merged"), End::Done { .. }));
    assert_eq!(f.git(&["rev-list", "--count", "--merges", "HEAD"]), "1");
    let shown = inspect(&f.root, None, false).unwrap();
    assert_eq!((shown.state, shown.prepared), (State::Clean, None));
}

#[test]
fn a_key_that_needs_a_passphrase_fails_with_an_explanation() {
    let f = fixture();
    f.stage("file", "text");
    let gpg = f.root.join(".git/fake-gpg");
    let script = "#!/bin/sh\necho \"tty=$GPG_TTY\" >&2\necho 'gpg: signing failed: No pinentry' >&2\nexit 2\n";
    fs::write(&gpg, script).unwrap();
    fs::set_permissions(&gpg, fs::Permissions::from_mode(0o755)).unwrap();
    git(&f.root, &["config", "gpg.program", gpg.to_str().unwrap()]);
    git(&f.root, &["config", "commit.gpgsign", "true"]);
    let shown = inspect(&f.root, None, false).unwrap();
    assert_eq!(shown.signs.as_deref(), Some("openpgp"));
    let run = Run::start(f.order("one", false));
    let End::Failed(text) = end(&run) else {
        panic!("signed");
    };
    assert!(text.contains("unlock the key"), "{text}");
    let lines = run.output.lock().unwrap().lines();
    assert!(lines.iter().any(|l| l == "tty="), "{lines:?}");
}
