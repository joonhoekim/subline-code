//! Notes on the command line, sent to a double of the session daemon that
//! records what would reach the program.
use std::{
    fs,
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
    time::Duration,
};
use subline_terminal_proto::{self as wire, Act, Notice, Request, Screen, SessionInfo};

fn slc(root: &Path, args: &[&str]) -> Output {
    let base = root.parent().unwrap();
    Command::new(env!("CARGO_BIN_EXE_subline-code"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", base)
        .env("SUBLINE_CODE_STATE_DIR", base.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", base.join("daemon.sock"))
        .current_dir(root)
        .stdin(Stdio::null())
        .arg("notes")
        .args(args)
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    let all = [&out.stdout[..], &out.stderr[..]].concat();
    String::from_utf8(all).unwrap()
}

/// A worktree with two notes, written in the format of the store.
fn worktree() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("repo");
    let git = Command::new("git").args(["init", "-q"]).arg(&root).status();
    assert!(git.unwrap().success());
    fs::write(root.join("a.rs"), "fn a() {\n    let b;\n}\n").unwrap();
    // A first change creates the private folder.
    assert!(slc(&root, &["clear", "--all"]).status.success());
    let folder = fs::read_dir(base.join("state/notes")).unwrap().next();
    let note = |id: u64, line: u32, code: &str, text: &str| {
        serde_json::json!({
            "id": id, "path": "a.rs", "side": "new", "line": line, "code": [code],
            "text": text, "created": 1
        })
    };
    let book = serde_json::json!({
        "root": root, "last": 2,
        "notes": [note(1, 1, "    let b;", "Unused?"), note(2, 9, "let gone;", "Old\nremark")]
    });
    let file = folder.unwrap().unwrap().path().join("notes.json");
    fs::write(&file, book.to_string()).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    fs::set_permissions(&file, mode).unwrap();
    (dir, root)
}

fn entry(id: u64, name: &str, program: &str, dir: &Path) -> SessionInfo {
    SessionInfo {
        program: Some(program.into()),
        cwd: Some(dir.to_string_lossy().into_owned()),
        ..SessionInfo::named(wire::SessionId(id), name)
    }
}

struct Double {
    list: Vec<SessionInfo>,
    /// The program asked for pastes to be marked.
    bracketed: bool,
    /// The user has typed something and not submitted it.
    draft: bool,
    /// What the input of the program shows at first.
    before: &'static str,
    /// The sessions once so many clients have come, or once text has.
    next: Option<(Next, Vec<SessionInfo>)>,
}

#[derive(PartialEq)]
enum Next {
    Client(usize),
    Paste,
    /// Never: the program shows nothing.
    Stuck,
}

impl Double {
    /// Answers `connections` clients and returns what they did.
    fn start(mut self, root: &Path, connections: usize) -> JoinHandle<Vec<Act>> {
        let path = root.parent().unwrap().join("daemon.sock");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(path).unwrap();
        thread::spawn(move || {
            let mut acts = vec![];
            for n in 0..connections {
                let (mut socket, _) = listener.accept().unwrap();
                if let Some((_, list)) = self.next.take_if(|(at, _)| *at == Next::Client(n)) {
                    self.list = list;
                }
                let mut shown = self.before.to_owned();
                let limit = Some(Duration::from_secs(10));
                socket.set_read_timeout(limit).unwrap();
                while let Ok(Some(request)) = wire::read(&mut socket) {
                    let answer = match request {
                        Request::Hello { .. } => Notice::Hello {
                            version: wire::VERSION,
                            build: "test".into(),
                        },
                        Request::List => Notice::Sessions(self.list.clone()),
                        Request::Session(_, act) => {
                            acts.push(act.clone());
                            match act {
                                Act::Peek { .. } => {
                                    let mut screen = screen(&shown);
                                    screen.modes.bracketed_paste = self.bracketed;
                                    Notice::Peek {
                                        name: self.list[0].name.clone(),
                                        screen: Some(screen),
                                    }
                                }
                                Act::Hold { unless_draft } => Notice::Held {
                                    taken: !(unless_draft && self.draft),
                                    draft: self.draft,
                                },
                                Act::Send { bytes, .. } | Act::Paste { bytes, .. } => {
                                    if let Some((_, list)) =
                                        self.next.take_if(|(at, _)| *at == Next::Paste)
                                    {
                                        self.list = list;
                                    }
                                    // The program shows what it got.
                                    if !matches!(self.next, Some((Next::Stuck, _))) {
                                        shown.push_str(&String::from_utf8_lossy(&bytes));
                                    }
                                    continue;
                                }
                                _ => continue,
                            }
                        }
                        other => panic!("unexpected request {other:?}"),
                    };
                    wire::write(&mut socket, &answer).unwrap();
                }
            }
            acts
        })
    }
}

/// The rows of an input box that holds `text`.
fn screen(text: &str) -> Screen {
    let text = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
    let rows: Vec<_> = text.split('\r').collect();
    let cell = |c| wire::Cell {
        c,
        extra: None,
        fg: wire::Color::Foreground,
        bg: wire::Color::Background,
        flags: 0,
        underline: None,
        link: None,
    };
    let row = |row: &&str| format!("{row:<80}").chars().take(80).collect::<Vec<_>>();
    Screen {
        cols: 80,
        rows: rows.len() as u16,
        cells: rows.iter().flat_map(row).map(cell).collect(),
        cursor: wire::Cursor {
            col: 0,
            row: 0,
            shape: wire::CursorShape::Block,
            visible: false,
            blinking: false,
        },
        modes: Default::default(),
        offset: 0,
        history: 0,
        above: 0,
        links: vec![],
        scrolled: 0,
        images: vec![],
    }
}

fn typed(acts: &[Act]) -> Vec<String> {
    let sent = acts.iter().filter_map(|act| match act {
        Act::Send { bytes, .. } | Act::Paste { bytes, .. } => {
            Some(String::from_utf8(bytes.clone()).unwrap())
        }
        _ => None,
    });
    sent.collect()
}

#[test]
fn an_agent_reads_resolves_and_clears_notes_by_itself() {
    let (_dir, root) = worktree();
    let out = slc(&root, &[]);
    let list = text(&out);
    assert!(out.status.success(), "{list}");
    // The code moved from line 1 to 2, and the other one is gone.
    assert!(
        list.contains("#1  not sent\na.rs:2\n>     let b;\nUnused?"),
        "{list}"
    );
    assert!(list.contains("#2  outdated · not sent"), "{list}");
    let json = |args: &[&str]| -> serde_json::Value {
        serde_json::from_slice(&slc(&root, args).stdout).unwrap()
    };
    let rows = json(&["list", "--json"]);
    assert_eq!(
        (&rows[0]["line"], &rows[0]["code"][0]),
        (&2.into(), &"    let b;".into())
    );
    assert_eq!(rows[1]["outdated"], true);
    assert!(slc(&root, &["resolve", "1"]).status.success());
    assert_eq!(json(&["--json"]).as_array().unwrap().len(), 1);
    assert_eq!(json(&["--json", "--all"]).as_array().unwrap().len(), 2);
    let refused = slc(&root, &["clear"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused).contains("--resolved (1) or --all (2)"),
        "{}",
        text(&refused)
    );
    assert!(!slc(&root, &["clear", "7"]).status.success());
    assert!(!slc(&root, &["resolve"]).status.success());
    assert!(text(&slc(&root, &["clear", "--resolved"])).contains("Deleted 1 of 2"));
    assert_eq!(json(&["--json", "--all"])[0]["id"], 2);
    assert!(text(&slc(&root, &["notes", "--help"])).contains("--no-enter"));
}

#[test]
fn a_send_pastes_under_a_hold_and_presses_enter_by_itself() {
    let (_dir, root) = worktree();
    let printed = text(&slc(&root, &["send", "--print"]));
    assert!(
        printed.contains("1. a.rs:2\n>     let b;\nUnused?"),
        "{printed}"
    );
    let list = || {
        vec![
            entry(3, "lead", "codex", &root),
            entry(4, "shell", "bash", &root),
        ]
    };
    let double = Double {
        list: list(),
        bracketed: true,
        draft: false,
        before: "> ",
        next: None,
    };
    let acts = double.start(&root, 2);
    let out = slc(&root, &["send"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(text(&out), "Sent to lead\n");
    let acts = acts.join().unwrap();
    let sent = typed(&acts);
    let paste = printed.trim_end().replace('\n', "\r");
    assert_eq!(sent, [format!("\x1b[200~{paste}\x1b[201~"), "\r".into()]);
    assert!(
        matches!(acts[0], Act::Hold { unless_draft: true }),
        "{acts:?}"
    );
    assert!(matches!(acts.last(), Some(Act::Release)));
    // Both notes are marked, so there is nothing new to send.
    assert!(text(&slc(&root, &[])).contains("#1  sent to lead"));
    assert!(text(&slc(&root, &["send"])).contains("No open notes"));

    // What the user typed is never submitted. Without Enter it stays theirs.
    let start = |draft, bracketed, connections| {
        let double = Double {
            list: list(),
            bracketed,
            draft,
            before: "> ",
            next: None,
        };
        double.start(&root, connections)
    };
    let acts = start(true, true, 2);
    let out = slc(&root, &["send", "1"]);
    assert!(!out.status.success() && text(&out).contains("did not submit"));
    assert!(typed(&acts.join().unwrap()).is_empty());
    let acts = start(true, true, 2);
    assert!(
        slc(&root, &["send", "1", "--no-enter", "--to", "lead"])
            .status
            .success()
    );
    let sent = typed(&acts.join().unwrap());
    assert!(
        sent.len() == 1 && sent[0].ends_with("Unused?\x1b[201~"),
        "{sent:?}"
    );
    // A shell would run the text.
    let acts = start(false, true, 2);
    let out = slc(&root, &["send", "1", "--to", "#4"]);
    assert!(!out.status.success() && text(&out).contains("Send without Enter"));
    assert!(typed(&acts.join().unwrap()).is_empty());
    // A program that takes each line as a command gets nothing.
    let acts = start(false, false, 2);
    let out = slc(&root, &["send", "1", "--to", "#4", "--no-enter"]);
    assert!(!out.status.success() && text(&out).contains("does not accept a paste"));
    assert!(typed(&acts.join().unwrap()).is_empty());
}

#[test]
fn a_session_that_waits_for_an_answer_gets_nothing() {
    let (_dir, root) = worktree();
    let mut lead = entry(3, "lead", "codex", &root);
    lead.status = Some(wire::Status {
        state: wire::Activity::Waiting,
        note: String::new(),
        since_ms: 1,
    });
    let double = Double {
        list: vec![lead],
        bracketed: true,
        draft: false,
        before: "> ",
        next: None,
    };
    let acts = double.start(&root, 2);
    let out = slc(&root, &["send"]);
    assert!(!out.status.success() && text(&out).contains("waiting for an answer"));
    assert!(typed(&acts.join().unwrap()).is_empty());
    assert!(text(&slc(&root, &[])).contains("#1  not sent"));
}

#[test]
fn a_number_that_belongs_to_another_program_now_gets_nothing() {
    let (_dir, root) = worktree();
    let agent = |name: &str, pid| SessionInfo {
        pid,
        ..entry(3, name, "codex", &root)
    };
    let send = |before: SessionInfo, at: Next, after: SessionInfo| {
        let double = Double {
            list: vec![before],
            bracketed: true,
            draft: false,
            before: "> ",
            next: Some((at, vec![after])),
        };
        let acts = double.start(&root, 2);
        let out = slc(&root, &["send", "1"]);
        assert!(!out.status.success(), "{}", text(&out));
        (text(&out), typed(&acts.join().unwrap()))
    };
    // Without a process to compare, as on another machine, the name decides.
    let (said, sent) = send(agent("lead", None), Next::Client(1), agent("other", None));
    assert!(said.contains("choose again") && sent.is_empty(), "{said}");
    // The same name with a new process.
    let mut programs = [0; 2].map(|_| Command::new("sleep").arg("60").spawn().unwrap());
    let [old, new] = [0, 1].map(|i| agent("lead", Some(programs[i].id())));
    let (said, sent) = send(old, Next::Client(1), new);
    for program in &mut programs {
        program.kill().unwrap();
        program.wait().unwrap();
    }
    assert!(said.contains("choose again") && sent.is_empty(), "{said}");
    // A program that shows nothing may not have read the text yet.
    let stuck = agent("lead", None);
    let (said, sent) = send(stuck.clone(), Next::Stuck, stuck);
    assert!(said.contains("did not show the text"), "{said}");
    assert_eq!(sent.len(), 1);
    // The agent ends right after the paste. Enter would run it in the shell.
    let (said, sent) = send(
        agent("lead", None),
        Next::Paste,
        entry(3, "lead", "bash", &root),
    );
    assert!(said.contains("not submitted"), "{said}");
    assert_eq!(sent.len(), 1);
    assert!(text(&slc(&root, &[])).contains("#1  not sent"));
}

#[test]
fn a_draft_only_the_screen_knows_is_not_submitted() {
    let (_dir, root) = worktree();
    // As after a hot restart of the daemon, which forgets what was typed.
    let double = Double {
        list: vec![entry(3, "lead", "codex", &root)],
        bracketed: true,
        draft: false,
        before: "> my draft ",
        next: None,
    };
    let acts = double.start(&root, 2);
    let out = slc(&root, &["send"]);
    let said = text(&out);
    assert!(
        !out.status.success() && said.contains("did not submit"),
        "{said}"
    );
    assert!(said.contains("may be in the input of lead"), "{said}");
    // The user's words and the paste stay as they are.
    assert_eq!(typed(&acts.join().unwrap()).len(), 1);
    assert!(text(&slc(&root, &[])).contains("#1  not sent"));
}

#[test]
fn an_alert_of_an_agent_that_reports_nothing_counts_as_a_question() {
    let (_dir, root) = worktree();
    let mut lead = entry(3, "lead", "codex", &root);
    (lead.active_ms, lead.notified_ms) = (1000, 1000);
    let double = Double {
        list: vec![lead],
        bracketed: true,
        draft: false,
        before: "> ",
        next: None,
    };
    let acts = double.start(&root, 2);
    let out = slc(&root, &["send"]);
    assert!(
        text(&out).contains("waiting for an answer"),
        "{}",
        text(&out)
    );
    assert!(typed(&acts.join().unwrap()).is_empty());
}
