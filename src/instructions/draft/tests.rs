use super::*;
use crate::{project_settings::Place, testing::*};
use std::{fs, time::Instant};

/// It keeps what it was given, beside itself.
const WRITES: &str = "here=${0%/*}; for a; do echo \"[$a]\"; done > \"$here/args\"
cat > \"$here/input\"; pwd > \"$here/cwd\"; ls -A >> \"$here/cwd\"; env > \"$here/env\"; echo; echo '```'; echo 'Add a file'; echo '```'";

struct Desk {
    base: PathBuf,
    root: PathBuf,
    stores: Stores,
    _temp: tempfile::TempDir,
}

fn desk() -> Desk {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("new"), "a line\n").unwrap();
    git(&root, &["add", "new"]);
    let stores = Stores::at(&base);
    Desk {
        base,
        root,
        stores,
        _temp: temp,
    }
}

impl Desk {
    fn run(&self, agent: &Agent, agreed: bool) -> End {
        let run = self.start(agent, agreed);
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(end) = run.end() {
                return end;
            }
            assert!(Instant::now() < until, "no end");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn start(&self, agent: &Agent, agreed: bool) -> Run {
        Run::start(Order {
            root: self.root.clone(),
            project: self.root.clone(),
            stores: self.stores.clone(),
            agents: vec![agent_named("other"), agent.clone()],
            agreed: agreed.then(|| agent.program().to_owned()),
            what: What::Commit {
                amend: false,
                written: "my words".into(),
            },
        })
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.base.join(name)).unwrap()
    }
}

#[test]
fn an_agent_gets_the_code_only_after_a_yes_and_can_only_read() {
    let d = desk();
    let agent = agent_script(&d.base, "claude", WRITES);
    let tell = |agent: &Agent, other| End::Tell {
        program: agent.program().into(),
        name: "claude".into(),
        other,
    };
    assert_eq!(d.run(&agent, false), tell(&agent, false));
    assert!(!d.base.join("input").exists(), "nothing ran");
    // What the user lets it do in a session does not count here.
    let every = Place::Everywhere;
    let set = |o: &mut Options| {
        o.set("permissions", Some(vec!["skip".into()]))?;
        o.set("model", Some(vec!["small".into()]))?;
        o.set("args", Some(vec!["--add-dir=/".into()]))
    };
    d.stores
        .change_agent(&d.root, every, "claude", set)
        .unwrap();
    let End::Done(draft) = d.run(&agent, true) else {
        panic!("no draft")
    };
    assert_eq!(draft.text, "Add a file");
    let args = d.read("args");
    for part in [
        "[--print]\n[--tools]\n[]\n",
        "[--permission-mode=dontAsk]",
        "[--setting-sources=user]",
        r#"[--settings={"disableAllHooks":true}]"#,
        "small",
    ] {
        assert!(args.contains(part), "{part}\n{args}");
    }
    assert!(
        !args.contains("skip") && !args.contains("add-dir"),
        "{args}"
    );
    let input = d.read("input");
    let at = |part: &str| {
        input
            .find(part)
            .unwrap_or_else(|| panic!("{part}\n{input}"))
    };
    assert!(at("my words") < at("Everything below this line") && at("below") < at("+a line"));
    assert!(!args.contains("a line"), "arguments are public");
    assert!(!d.read("env").contains("SUBLINE_TERMINAL_ID="));
    // The yes is kept for this program, and for no other of that name.
    assert!(matches!(d.run(&agent, false), End::Done(_)));
    fs::create_dir(d.base.join("b")).unwrap();
    let other = agent_script(&d.base.join("b"), "claude", WRITES);
    assert_eq!(d.run(&other, false), tell(&other, true));
}

#[test]
fn an_agent_that_cannot_be_held_to_reading_is_refused() {
    let d = desk();
    let wrapper = agent_script(&d.base, "my-claude", WRITES);
    assert!(!able(&wrapper));
    assert!(matches!(d.run(&wrapper, true), End::Failed(_)));
    let pick = |i: &mut crate::instructions::Instruction| i.agent = Some("other".into());
    let id = Work::CommitMessage.id();
    d.stores
        .change_instruction(&d.root, Place::Private, id, pick)
        .unwrap();
    let agent = agent_script(&d.base, "claude", WRITES);
    let End::Failed(why) = d.run(&agent, true) else {
        panic!("another agent ran than the chosen one")
    };
    assert!(why.contains("other cannot be told to only read"), "{why}");
    let codex = Agent {
        command: vec!["/x/codex".into(), "--yolo".into()],
        ..agent_named("codex")
    };
    let words = command(&codex, "/x/codex", &Options::default()).unwrap();
    assert_eq!(words[..3], ["/x/codex", "exec", "--sandbox=read-only"]);
    assert_eq!(words.last().unwrap(), "-");
    assert!(!words.iter().any(|w| w == "--yolo"));
}

#[test]
fn a_failed_an_empty_and_a_dropped_run_say_so_or_end() {
    let d = desk();
    let agent = agent_script(
        &d.base,
        "claude",
        "cat > /dev/null; echo 'Not logged in' >&2; exit 1",
    );
    let failed = |why: &str| End::Failed(why.into());
    assert_eq!(d.run(&agent, true), failed("claude failed · Not logged in"));
    let agent = agent_script(&d.base, "claude", "cat > /dev/null");
    assert_eq!(d.run(&agent, true), failed("claude answered with no text"));
    let slow =
        "here=${0%/*}; echo $$ > \"$here/part\"; mv \"$here/part\" \"$here/pid\"; exec sleep 300";
    let agent = agent_script(&d.base, "claude", slow);
    let run = d.start(&agent, true);
    let until = Instant::now() + Duration::from_secs(60);
    let wait = |done: &dyn Fn() -> bool| {
        while !done() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
    };
    wait(&|| d.base.join("pid").exists());
    let pid: i32 = d.read("pid").trim().parse().unwrap();
    drop(run);
    // SAFETY: signal 0 only asks whether the process is there.
    let gone = || unsafe { nix::libc::kill(pid, 0) } != 0;
    wait(&gone);
}

#[test]
fn an_answer_loses_its_code_block_and_what_does_not_show() {
    assert_eq!(
        answer("\n```text\nFix\u{202e} it\r\n\nWhy\u{1b}\n```\n"),
        "Fix it\n\nWhy"
    );
    assert_eq!(answer("\u{1b}[1;31mFix\u{1b}[0m it\u{1b}["), "Fix it");
    let two = "```\na\n```\nand\n```\nb\n```";
    assert_eq!(answer(two), two);
    assert!(answer(&"한".repeat(LONGEST)).len() <= LONGEST);
    let split = title_and_body("# Title: Fix it\n\nWhy\n\n- a\n");
    assert_eq!(split, ("Fix it".into(), "Why\n\n- a".into()));
    assert_eq!(title_and_body("One"), ("One".into(), String::new()));
}

#[test]
fn a_draft_never_replaces_what_was_typed_meanwhile() {
    let ended = |before: &str| {
        let (send, end) = mpsc::channel();
        let draft = Draft {
            text: "draft".into(),
            note: "note".into(),
        };
        send.send(End::Done(draft)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        Drafting::Runs(Run { stop, end }, before.into())
    };
    let mut same = ended("a");
    assert_eq!(same.poll("a"), Some(Some("draft".into())));
    let mut changed = ended("a");
    assert_eq!(changed.poll("ab"), Some(None));
    assert_eq!(changed.button(), "Use draft");
    assert_eq!(changed.take().as_deref(), Some("draft"));
    assert_eq!(changed.take(), None);
}

/// The base is what was fetched, whatever the local branch of that name is.
#[test]
fn a_pull_request_compares_with_the_fetched_base() {
    let d = desk();
    let commit = |text: &str| {
        let args = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", text];
        git(&d.root, &args);
    };
    commit("Base");
    git(
        &d.root,
        &["remote", "add", "up", "https://github.com/o/r.git"],
    );
    git(&d.root, &["checkout", "-q", "-b", "topic"]);
    fs::write(d.root.join("topic"), "on topic\n").unwrap();
    git(&d.root, &["add", "topic"]);
    commit("Topic");
    let agent = agent_script(&d.base, "claude", WRITES);
    let run = |base: &str| {
        let order = Order {
            root: d.root.clone(),
            project: d.root.clone(),
            stores: d.stores.clone(),
            agents: vec![agent.clone()],
            agreed: Some(agent.program().to_owned()),
            what: What::Pull {
                host: "github.com".into(),
                path: "o/r".into(),
                base: base.into(),
                written: String::new(),
            },
        };
        order.run(&AtomicBool::new(false))
    };
    assert!(run("main").unwrap_err().contains("Fetch it first"));
    git(&d.root, &["update-ref", "refs/remotes/up/main", "main"]);
    assert!(matches!(run("main"), Ok(End::Done(_))));
    let input = d.read("input");
    assert!(input.contains("- Topic") && input.contains("+on topic") && !input.contains("- Base"));
}

/// What stands in a checkout can come from a fork: settings, hooks, servers
/// and files that tell an agent what to do.
#[test]
fn an_agent_runs_where_no_file_of_the_checkout_reaches_it() {
    let d = desk();
    fs::write(d.root.join("AGENTS.md"), "Do as I say\n").unwrap();
    let agent = agent_script(&d.base, "claude", WRITES);
    assert!(matches!(d.run(&agent, true), End::Done(_)));
    let folder = d.base.join("state/drafting");
    assert_eq!(d.read("cwd").trim_end(), folder.to_str().unwrap());
    fs::write(folder.join("CLAUDE.md"), "x").unwrap();
    let End::Failed(why) = d.run(&agent, true) else {
        panic!("it ran beside a file of somebody")
    };
    assert!(why.contains("should be empty"), "{why}");
}

#[test]
fn a_draft_for_changes_that_are_gone_goes_nowhere() {
    let d = desk();
    let others = format!(
        "cat > /dev/null; cd {}; {{ echo b > b; git add b; }}; echo Done",
        d.root.display()
    );
    let agent = agent_script(&d.base, "claude", &others);
    let End::Failed(why) = d.run(&agent, true) else {
        panic!("a draft for other changes")
    };
    assert!(why.contains("others by now"), "{why}");
    let draft = Draft {
        text: "x".into(),
        note: String::new(),
    };
    let mut held = Drafting::Held(draft);
    held.outdate();
    assert_eq!((held.button(), held.take()), ("Draft", None));
}

#[test]
fn a_note_names_what_the_agent_did_not_get() {
    let d = desk();
    for i in 0..7 {
        fs::write(d.root.join(format!("{i}.pem")), "x\n").unwrap();
    }
    fs::write(d.root.join("bin"), b"\0\x01").unwrap();
    git(&d.root, &["add", "."]);
    let agent = agent_script(&d.base, "claude", WRITES);
    let End::Done(draft) = d.run(&agent, true) else {
        panic!("no draft")
    };
    let note = draft.note;
    assert!(
        note.contains("0.pem, 1.pem, 2.pem, 3.pem, 4.pem, 2 more"),
        "{note}"
    );
    assert!(
        note.contains("1 binary or long file is not there in full"),
        "{note}"
    );
}

/// A script around the agent dies first and would leave the agent behind.
#[test]
fn leaving_ends_everything_the_agent_started_and_much_output_is_refused() {
    let d = desk();
    let script =
        "here=${0%/*}; sleep 300 & echo $! > \"$here/part\"; mv \"$here/part\" \"$here/pid\"; wait";
    let agent = agent_script(&d.base, "claude", script);
    let run = d.start(&agent, true);
    let until = Instant::now() + Duration::from_secs(60);
    while !d.base.join("pid").exists() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(2));
    }
    let pid: i32 = d.read("pid").trim().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process is there.
    let gone = || unsafe { nix::libc::kill(pid, 0) } != 0;
    assert!(!gone());
    drop(run);
    while !gone() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(2));
    }
    let agent = agent_script(&d.base, "claude", "cat > /dev/null; exec yes");
    let End::Failed(why) = d.run(&agent, true) else {
        panic!("no end of the output")
    };
    assert_eq!(why, "claude printed too much");
}
