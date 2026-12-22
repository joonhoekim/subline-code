//! Text that the user sends to a session chosen by the user.
use super::{Typed, Typing, Why, front};
use crate::{
    ports,
    sessions::{self, Session, clean},
    tasks::observe::{self, Doing},
};
use std::cell::Cell;
use subline_terminal_proto::{
    self as wire, Activity, SessionId, SessionInfo, Stream, activity::State,
};

/// In bytes. An agent reads a longer text by itself, from a file or a command.
pub const LIMIT: usize = 128 * 1024;

/// The sessions that can get text, the likely one first. `shown` are the
/// open terminal tabs with the active one first.
pub fn candidates(sessions: &[Session], shown: &[u64], last: Option<&str>) -> Vec<Session> {
    let mut found = sessions.to_vec();
    found.sort_by_key(|s| {
        let agent = s.agent_program.is_some();
        let tab = shown.iter().position(|id| *id == s.id);
        (
            !agent,
            // Text usually goes back to where the last one went.
            last != Some(&*s.name),
            s.depth,
            tab.unwrap_or(usize::MAX),
            s.activity.state == Some(State::Error),
        )
    });
    found
}

/// The session the user chose. After a restart of the daemon its number may
/// belong to another one.
#[derive(Clone, Debug)]
pub struct To {
    id: u64,
    name: String,
    identity: Option<String>,
    agent: bool,
}

impl From<&Session> for To {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id,
            name: s.name.clone(),
            identity: s.identity.clone(),
            agent: s.agent_program.is_some(),
        }
    }
}

impl To {
    pub fn new(socket: &Stream, s: &SessionInfo) -> Self {
        Self {
            id: s.id.0,
            name: sessions::display_name(s),
            identity: identity(socket, s),
            agent: sessions::agent_program(s).is_some(),
        }
    }

    /// Whether an agent was in front there. A shell runs what an agent reads.
    pub fn agent(&self) -> bool {
        self.agent
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the session can still get the text.
    fn look(&self, socket: &Stream, list: &[SessionInfo], how: How) -> Result<(), Why> {
        let live = |s: &&SessionInfo| s.id == SessionId(self.id) && s.ended.is_none();
        let s = list.iter().find(live).ok_or(Why::Gone)?;
        let same = match &self.identity {
            Some(_) => identity(socket, s) == self.identity,
            None => sessions::display_name(s) == self.name,
        };
        if !same {
            return Err(Why::Changed);
        }
        if sessions::is_workbench(&s.name, s.program.as_deref()) {
            return Err(Why::Workbench);
        }
        // An agent in the background does not read what is typed.
        let shell = self.identity.is_some() && s.pid.is_some_and(front::shell_reads);
        let agent = sessions::agent_program(s).is_some() && !shell;
        match how {
            How::Command if agent != self.agent => return Err(Why::Changed),
            How::Enter if !agent => return Err(Why::NoAgent),
            _ => {}
        }
        let told = s.status.as_ref().map(|told| told.state);
        let program = s.program.as_deref().unwrap_or_default();
        // The bell of a shell asks nothing.
        let asks = agent && observe::doing(s, program, observe::now_ms()).0 == Doing::Waiting;
        match asks || told == Some(Activity::Waiting) {
            true => Err(Why::Waiting),
            false => Ok(()),
        }
    }

    fn explain(&self, why: Why) -> String {
        let name = &self.name;
        match why {
            Why::Gone => "The session has ended. Choose another one.".into(),
            Why::Changed => {
                format!("Another program runs in {name} now. Go back and choose again.")
            }
            Why::Workbench => "Choose a session that is not a workbench".into(),
            Why::NoAgent | Why::NotInFront | Why::NoReport => format!(
                "{name} runs no coding agent, and a shell would run the text as commands. Send without Enter."
            ),
            Why::Waiting => format!("{name} is waiting for an answer. Give it first."),
            Why::Draft => format!(
                "{name} has text you typed and did not submit. Submit or clear it, or send without Enter."
            ),
            Why::Held => format!("Something else is typing into {name}. Try again."),
            Why::Unreadable => format!("The screen of {name} cannot be read. Try again."),
            Why::NoPaste => {
                format!("{name} does not accept a paste now. Copy the text instead.")
            }
            Why::NotShown => format!("{name} did not show the text."),
            Why::Slow => format!("{name} was too slow."),
            Why::InUse
            | Why::Working
            | Why::NotNeeded
            | Why::AtRest
            | Why::OtherTurn
            | Why::NoStop => format!("{name} is in use. Try again."),
        }
    }
}

/// None for a daemon on another machine. Then only the name is known.
fn identity(socket: &Stream, s: &SessionInfo) -> Option<String> {
    let roots = ports::roots(socket, std::slice::from_ref(s));
    roots.get(&s.id.0)?.identity()
}

/// What the user wants of the session.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// The text alone.
    Paste,
    /// With Enter, for an agent.
    Enter,
    /// Made for what was in front there, an agent or a shell.
    Command,
}

/// Paste `text` into the session, followed by Enter if `enter` says so. Runs
/// away from the input thread. Returns the name of the session. After an error
/// nothing was typed, unless the message says so.
pub fn deliver(to: &To, text: &str, enter: bool) -> Result<String, String> {
    let how = if enter { How::Enter } else { How::Paste };
    put(to, text, enter, how)
}

/// The same for a quick command, which may be one for a shell.
pub fn command(to: &To, text: &str, enter: bool) -> Result<String, String> {
    put(to, text.trim_end_matches('\n'), enter, How::Command)
}

fn put(to: &To, text: &str, enter: bool, how: How) -> Result<String, String> {
    let connect = || sessions::connect().map_err(|e| clean(&e.to_string()));
    put_on(connect, to, text, enter, how)
}

fn put_on(
    connect: impl FnOnce() -> Result<Stream, String>,
    to: &To,
    text: &str,
    enter: bool,
    how: How,
) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("There is no text to send".into());
    }
    if text.len() > LIMIT {
        return Err(format!(
            "The text is over {} KiB. Choose less of it.",
            LIMIT / 1024
        ));
    }
    let partly = |e: String| {
        let name = &to.name;
        format!("{e} The text may be in the input of {name}, not submitted.")
    };
    let started = Cell::new(false);
    let mut socket = connect()?;
    let typed = Typing {
        id: SessionId(to.id),
        text,
        enter,
        take_back: false,
        shell: how == How::Command && !to.agent,
        from: wire::env::own_session(),
    }
    .run(
        &mut socket,
        |socket| {
            let list = sessions::list(socket)?;
            Ok(to.look(socket, &list, how))
        },
        || {
            started.set(true);
            Ok(true)
        },
    );
    match typed {
        Ok(Typed::Sent) => Ok(to.name.clone()),
        Ok(Typed::Refused(Why::NoPaste)) if how == How::Command && !to.agent => Err(format!(
            "{} would run each line. Send one line or use a new tab.",
            to.name
        )),
        Ok(Typed::Refused(why)) => Err(to.explain(why)),
        Ok(Typed::Unsent(why)) => Err(partly(to.explain(why))),
        Err(e) => {
            let e = clean(&format!("{e:#}"));
            Err(if started.get() { partly(e) } else { e })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use subline_terminal_proto::{Act, Cell, Color, Cursor, CursorShape, Notice, Request, Screen};

    struct Shell {
        info: SessionInfo,
        bracketed: bool,
        draft: bool,
        /// It shows what is typed, unlike a password prompt.
        echo: bool,
    }

    fn shell(program: &str) -> Shell {
        Shell {
            info: SessionInfo {
                program: Some(program.into()),
                ..SessionInfo::named(SessionId(4), "work")
            },
            bracketed: true,
            draft: false,
            echo: true,
        }
    }

    fn screen(text: &str, bracketed: bool) -> Screen {
        let cell = |c| Cell {
            c,
            extra: None,
            fg: Color::Foreground,
            bg: Color::Background,
            flags: 0,
            underline: None,
            link: None,
        };
        let mut screen = Screen {
            cols: text.chars().count() as u16,
            rows: 1,
            cells: text.chars().map(cell).collect(),
            cursor: Cursor {
                col: 0,
                row: 0,
                shape: CursorShape::Block,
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
        };
        screen.modes.bracketed_paste = bracketed;
        screen
    }

    /// Send a quick command made for `to` to a daemon with `shell`. What
    /// came of it and what was typed.
    fn run(to: &To, mut shell: Shell, text: &str, enter: bool) -> (Result<String, String>, String) {
        let (ours, mut theirs) = Stream::pair().unwrap();
        let daemon = std::thread::spawn(move || {
            let mut typed = String::new();
            while let Ok(Some(request)) = wire::read::<Request>(&mut theirs) {
                let answer = match request {
                    Request::List => Notice::Sessions(vec![shell.info.clone()]),
                    Request::Session(_, Act::Peek { .. }) => Notice::Peek {
                        name: "work".into(),
                        screen: Some(screen("me@host $ ", shell.bracketed)),
                    },
                    Request::Session(_, Act::Hold { unless_draft }) => Notice::Held {
                        taken: !(unless_draft && shell.draft),
                        draft: shell.draft,
                    },
                    Request::Session(_, act @ (Act::Send { .. } | Act::Paste { .. })) => {
                        let (Act::Send { bytes, .. } | Act::Paste { bytes, .. }) = &act else {
                            unreachable!()
                        };
                        // The daemon takes no text for a draft that comes as keys.
                        let text = bytes.iter().any(|b| *b >= b' ');
                        assert_eq!(matches!(act, Act::Paste { .. }), text, "{act:?}");
                        typed.push_str(std::str::from_utf8(bytes).unwrap());
                        shell.info.active_ms += u64::from(shell.echo);
                        continue;
                    }
                    _ => continue,
                };
                wire::write(&mut theirs, &answer).unwrap();
            }
            typed
        });
        let result = put_on(|| Ok(ours), to, text, enter, How::Command);
        (result, daemon.join().unwrap())
    }

    fn to(agent: bool) -> To {
        To {
            id: 4,
            name: "work".into(),
            identity: None,
            agent,
        }
    }

    #[test]
    fn a_quick_command_runs_in_a_shell_whose_prompt_is_in_front_of_it() {
        let (result, typed) = run(&to(false), shell("bash"), "make\ntest", true);
        assert_eq!(result.unwrap(), "work");
        assert_eq!(typed, "\x1b[200~make\rtest\x1b[201~\r");
        // A bell of the shell is no question.
        let mut rang = shell("bash");
        (rang.info.active_ms, rang.info.notified_ms) = (1000, 1000);
        assert!(run(&to(false), rang, "make", true).0.is_ok());
        // A shell that knows no paste gets one line, or lines to run.
        let old = || Shell {
            bracketed: false,
            ..shell("dash")
        };
        assert_eq!(run(&to(false), old(), "make", false).1, "make");
        assert_eq!(run(&to(false), old(), "a\nb", true).1, "a\rb\r");
        let (refused, typed) = run(&to(false), old(), "a\nb", false);
        assert!(refused.unwrap_err().contains("run each line") && typed.is_empty());
    }

    #[test]
    fn a_quick_command_stays_out_of_a_draft_a_question_and_a_changed_program() {
        let nothing = |to: &To, shell, part: &str| {
            let (result, typed) = run(to, shell, "make", true);
            let error = result.unwrap_err();
            assert!(error.contains(part) && typed.is_empty(), "{error} {typed}");
        };
        let mut draft = shell("bash");
        draft.draft = true;
        nothing(&to(false), draft, "did not submit");
        nothing(&to(true), shell("bash"), "Another program");
        nothing(&to(false), shell("codex"), "Another program");
        let mut asks = shell("codex");
        asks.info.status = Some(wire::Status {
            state: Activity::Waiting,
            note: String::new(),
            since_ms: 1,
        });
        nothing(&to(true), asks, "waiting for an answer");
        // Text that does not show, as at a password prompt, gets no Enter.
        let mut quiet = shell("bash");
        quiet.echo = false;
        let (result, typed) = run(&to(false), quiet, "make", true);
        assert!(result.unwrap_err().contains("did not show"));
        assert!(!typed.ends_with('\r'));
    }
}
