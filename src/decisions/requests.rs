//! What an agent's hook holds in the session daemon until somebody answers:
//! the use of a tool, or a question of the agent's own.
use super::{Part, Reply, Verdict, body};
use crate::{
    sessions::{self, clean},
    tasks::{Whose, state_dir, whose},
};
use nix::libc;
use std::{
    collections::HashMap,
    io,
    os::fd::AsRawFd,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use subline_core::Store;
use subline_terminal_proto::{
    self as wire, Decision, Notice, Pending, Permission, SessionInfo, Stream,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub pending: Pending,
    /// The folder of its session.
    pub root: PathBuf,
}

/// Whether two are the same request with the same contents. The session may
/// have another name by now. A hot restart of the daemon keeps the number and
/// works out anew when it was asked, which differs a little. Without a hot
/// restart the numbers start over, and then the time is another one.
pub fn same(a: &Pending, b: &Pending) -> bool {
    const APART_MS: u64 = 10_000;
    (a.id, &a.asked) == (b.id, &b.asked) && a.since_ms.abs_diff(b.since_ms) < APART_MS
}

/// In a line: the tool and the start of what it runs or changes.
pub fn summary(asked: &Permission) -> String {
    if let Some(question) = asked.questions.first() {
        return body::visible(&question.text.replace('\n', " "));
    }
    let input: Option<serde_json::Value> = serde_json::from_str(&asked.input).ok();
    let field = |name| input.as_ref()?.get(name)?.as_str();
    let what = ["command", "file_path", "url", "plan"]
        .into_iter()
        .find_map(field);
    let what = what.unwrap_or(&asked.input).replace('\n', " ");
    format!("{}: {}", body::visible(&asked.tool), body::visible(&what))
}

/// The choices of a card. For the use of a tool, once comes before the
/// lasting ones, as in [`decision`].
pub fn parts(asked: &Permission) -> Vec<Part> {
    if asked.questions.is_empty() {
        let mut options = vec![("Allow this once".to_owned(), String::new())];
        options.extend(
            asked
                .always
                .iter()
                .map(|words| (words.clone(), "Lasting, as the agent words it".to_owned())),
        );
        return vec![Part {
            text: body::request(asked),
            options,
            recommended: None,
            several: false,
            other: false,
        }];
    }
    let part = |q: &wire::Question| Part {
        text: body::lines(&q.text),
        options: q
            .options
            .iter()
            .map(|o| (o.label.clone(), o.description.clone()))
            .collect(),
        recommended: None,
        several: q.several,
        other: q.other,
    };
    asked.questions.iter().map(part).collect()
}

pub fn decision(asked: &Permission, verdict: Verdict) -> Result<Decision, String> {
    let replies = match verdict {
        Verdict::Refuse(why) => return Ok(Decision::Deny(why)),
        Verdict::Answers(replies) => replies,
    };
    if asked.questions.is_empty() {
        return match replies.as_slice() {
            [Reply::Options(picked)] => match picked.as_slice() {
                [0] => Ok(Decision::Allow),
                [n] if *n <= asked.always.len() => Ok(Decision::Always(*n as u32 - 1)),
                _ => Err("choose one of the options".into()),
            },
            _ => Err("choose one of the options".into()),
        };
    }
    let questions = asked.questions.iter().zip(replies);
    let answers = questions.map(|(q, reply)| {
        let labels: Vec<_> = q.options.iter().map(|o| o.label.clone()).collect();
        reply.words(&labels)
    });
    Ok(Decision::Choose(answers.collect()))
}

pub fn place(session: &SessionInfo) -> PathBuf {
    let dir = session.dir.as_ref().or(session.cwd.as_ref());
    dir.map(PathBuf::from).unwrap_or_default()
}

/// Everything held now, of all sessions.
pub fn held(socket: &mut Stream) -> io::Result<Vec<Pending>> {
    wire::write(socket, &wire::Request::Permissions { watch: false })?;
    loop {
        if let Notice::Permissions(list) = sessions::receive(socket)? {
            return Ok(list);
        }
    }
}

/// Answer a request that was shown, if it is still held as it was shown.
pub fn answer(socket: &mut Stream, shown: &Pending, decision: Decision) -> Result<(), String> {
    let text = |e: io::Error| clean(&e.to_string());
    let held = held(socket).map_err(text)?;
    match held.iter().find(|p| p.id == shown.id) {
        None => {
            return Err(
                "the request is over: it was answered elsewhere, or its time ran out".into(),
            );
        }
        Some(now) if !same(now, shown) => {
            return Err("the request is not the one that was shown. Read it again".into());
        }
        Some(_) => {}
    }
    let from = wire::env::own_session();
    let id = shown.id;
    wire::write(socket, &wire::Request::Answer { id, decision, from }).map_err(text)?;
    // Nothing comes back when it was taken. What is asked next says so.
    wire::write(socket, &wire::Request::List).map_err(text)?;
    while !matches!(
        sessions::receive(socket).map_err(text)?,
        Notice::Sessions(_)
    ) {}
    Ok(())
}

/// How long hooks try to reach a daemon that went away.
const RESTART: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Shared {
    list: Mutex<Vec<Request>>,
    changed: AtomicBool,
}

/// Follows the requests of sessions the user opened. It waits on the daemon
/// and costs nothing in between.
pub struct Watch(Arc<Shared>);

impl Watch {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let weak = Arc::downgrade(&shared);
        thread::spawn(move || {
            let mut lost = None;
            while weak.strong_count() > 0 {
                // An older daemon knows no requests, and then there are none.
                if let Ok(socket) = sessions::connect() {
                    let _ = follow(socket, &weak, &mut lost);
                }
                // A hot restart is over within moments, and hooks hold on to
                // their requests meanwhile. So does this.
                let since = *lost.get_or_insert_with(Instant::now);
                let gone = since.elapsed() > RESTART;
                if gone {
                    publish(&weak, vec![]);
                }
                thread::sleep(Duration::from_secs(if gone { 3 } else { 1 }));
            }
        });
        Self(shared)
    }

    /// The requests after a change.
    pub fn latest(&self) -> Option<Vec<Request>> {
        let changed = self.0.changed.swap(false, Ordering::AcqRel);
        changed.then(|| self.0.list.lock().unwrap().clone())
    }
}

fn publish(shared: &Weak<Shared>, list: Vec<Request>) {
    let Some(shared) = shared.upgrade() else {
        return;
    };
    let mut now = shared.list.lock().unwrap();
    if *now != list {
        *now = list;
        shared.changed.store(true, Ordering::Release);
    }
}

fn follow(mut socket: Stream, shared: &Weak<Shared>, lost: &mut Option<Instant>) -> io::Result<()> {
    wire::write(&mut socket, &wire::Request::Permissions { watch: true })?;
    socket.set_read_timeout(None)?;
    let mut held: Vec<Pending> = vec![];
    // Those from before the connection ended, until their hooks are back.
    let mut before = match (&lost, shared.upgrade()) {
        (Some(_), Some(shared)) => shared.list.lock().unwrap().clone(),
        _ => vec![],
    };
    let back = Instant::now() + RESTART;
    // Whose a session is does not change while a request of it is held.
    let mut known: HashMap<u64, Option<Request>> = HashMap::new();
    while shared.strong_count() > 0 {
        if !before.is_empty() && !arrives(&socket, back) {
            before.clear();
            publish(shared, shown(&held, &known, &before));
            continue;
        }
        match sessions::receive(&mut socket)? {
            Notice::Permissions(list) => {
                held = list;
                *lost = None;
            }
            Notice::Asked(pending) => {
                held.retain(|p| p.id != pending.id);
                held.push(pending);
            }
            Notice::AskOver { id, .. } => {
                held.retain(|p| p.id != id);
                before.retain(|r| r.pending.id != id);
            }
            _ => continue,
        }
        let same =
            |p: &Pending, r: &Option<Request>| r.as_ref().is_none_or(|r| same(&r.pending, p));
        known.retain(|id, r| held.iter().any(|p| p.id == *id && same(p, r)));
        let new: Vec<_> = held.iter().filter(|p| !known.contains_key(&p.id)).collect();
        if !new.is_empty() {
            for (pending, request) in users(new)? {
                known.insert(pending, request);
            }
        }
        before.retain(|r| held.iter().all(|p| p.id != r.pending.id));
        publish(shared, shown(&held, &known, &before));
    }
    Ok(())
}

fn shown(
    held: &[Pending],
    known: &HashMap<u64, Option<Request>>,
    before: &[Request],
) -> Vec<Request> {
    let now = held.iter().filter_map(|p| known.get(&p.id)?.clone());
    before.iter().cloned().chain(now).collect()
}

/// Whether the daemon says something, or goes away, until then.
fn arrives(socket: &Stream, until: Instant) -> bool {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let mut poll = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid entry, and the socket outlives the call.
        match unsafe { libc::poll(&mut poll, 1, left.as_millis() as i32) } {
            0 => return false,
            1 => return true,
            _ if left.is_zero() => return false,
            // A signal came in between.
            _ => {}
        }
    }
}

/// Which of these come from a session the user opened.
fn users(new: Vec<&Pending>) -> io::Result<Vec<(u64, Option<Request>)>> {
    let mut socket = sessions::connect()?;
    let list = sessions::list(&mut socket)?;
    let daemon = crate::tasks::local_daemon().map_err(io::Error::other)?;
    let db = state_dir().and_then(|dir| Store::reader(&dir));
    let db = db.map_err(|e| io::Error::other(e.to_string()))?;
    Ok(new
        .into_iter()
        .map(|p| {
            // When it cannot be told, the agent's own screen still asks.
            let own = whose(db.as_ref(), &daemon, &list, p.asked.session);
            let session = list.iter().find(|s| s.id == p.asked.session);
            let request = session
                .filter(|_| matches!(own, Ok(Whose::User)))
                .map(|session| Request {
                    pending: p.clone(),
                    root: place(session),
                });
            (p.id, request)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(input: &str, always: &[&str]) -> Permission {
        Permission {
            session: wire::SessionId(3),
            agent: "claude".into(),
            tool: "Bash".into(),
            input: input.into(),
            always: always.iter().map(|s| s.to_string()).collect(),
            questions: vec![],
            cwd: None,
        }
    }

    #[test]
    fn the_choice_on_the_card_is_the_decision_that_is_sent() {
        let tool = asked(
            r#"{"command":"make\ntest"}"#,
            &["always make", "always all"],
        );
        assert_eq!(summary(&tool), "Bash: make test");
        let labels: Vec<_> = parts(&tool)[0]
            .options
            .iter()
            .map(|o| o.0.clone())
            .collect();
        assert_eq!(labels, ["Allow this once", "always make", "always all"]);
        let picked = |i| Verdict::Answers(vec![Reply::Options(vec![i])]);
        assert_eq!(decision(&tool, picked(0)), Ok(Decision::Allow));
        assert_eq!(decision(&tool, picked(2)), Ok(Decision::Always(1)));
        assert!(decision(&tool, picked(3)).is_err());
        assert!(decision(&tool, Verdict::Answers(vec![Reply::Words("yes".into())])).is_err());
        let no = decision(&tool, Verdict::Refuse("use just".into()));
        assert_eq!(no, Ok(Decision::Deny("use just".into())));

        let question = |several| wire::Question {
            text: "Which?".into(),
            header: String::new(),
            options: ["Red", "Blue"]
                .map(|label| wire::Choice {
                    label: label.into(),
                    description: String::new(),
                })
                .to_vec(),
            several,
            other: true,
        };
        let asks = Permission {
            questions: vec![question(true), question(false)],
            ..asked("{}", &[])
        };
        let replies = vec![Reply::Options(vec![0, 1]), Reply::Words("green".into())];
        let choose = vec![vec!["Red".to_owned(), "Blue".into()], vec!["green".into()]];
        assert_eq!(
            decision(&asks, Verdict::Answers(replies)),
            Ok(Decision::Choose(choose))
        );
    }

    /// A daemon that holds one request and refuses the answer `Deny`.
    fn daemon(held: Vec<Pending>) -> (Stream, thread::JoinHandle<Vec<Decision>>) {
        let (own, mut other) = Stream::pair().unwrap();
        let served = thread::spawn(move || {
            let mut answers = vec![];
            while let Ok(Some(request)) = wire::read::<wire::Request>(&mut other) {
                let notice = match request {
                    wire::Request::Permissions { .. } => Notice::Permissions(held.clone()),
                    wire::Request::Answer { decision, .. } => {
                        let refused = matches!(decision, Decision::Deny(_));
                        answers.push(decision);
                        if !refused {
                            continue;
                        }
                        Notice::Error("no request 7: it was answered, or is over".into())
                    }
                    _ => Notice::Sessions(vec![]),
                };
                // Whoever was refused does not wait for the rest.
                if wire::write(&mut other, &notice).is_err() {
                    break;
                }
            }
            answers
        });
        (own, served)
    }

    #[test]
    fn an_answer_goes_only_to_the_request_that_was_shown() {
        let shown = Pending {
            id: 7,
            asked: asked(r#"{"command":"make"}"#, &[]),
            name: "one".into(),
            since_ms: 5,
            until_ms: 9,
        };
        let renamed = Pending {
            name: "two".into(),
            // As after a hot restart.
            since_ms: 9,
            ..shown.clone()
        };
        let another = Pending {
            since_ms: 60_000,
            ..shown.clone()
        };
        let mut other = shown.clone();
        other.asked.input = r#"{"command":"make clean"}"#.into();
        for (held, decision, reason) in [
            (vec![renamed], Decision::Allow, None),
            (
                vec![shown.clone()],
                Decision::Deny("".into()),
                Some("it was answered"),
            ),
            (
                vec![other],
                Decision::Allow,
                Some("not the one that was shown"),
            ),
            (
                vec![another],
                Decision::Allow,
                Some("not the one that was shown"),
            ),
            (vec![], Decision::Allow, Some("is over")),
        ] {
            let (mut socket, served) = daemon(held);
            let result = answer(&mut socket, &shown, decision);
            drop(socket);
            let sent = served.join().unwrap();
            match reason {
                None => assert_eq!((result, sent.len()), (Ok(()), 1)),
                Some(reason) => assert!(result.unwrap_err().contains(reason)),
            }
        }
    }
}
