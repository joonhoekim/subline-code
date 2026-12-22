use super::{
    client::{Found, ask_in, windows_in},
    server::{Server, Step},
    *,
};
use crate::testing::*;
use std::{os::unix::net::UnixListener, thread};

/// A folder that only its owner may open, as the runtime directory is.
fn private() -> tempfile::TempDir {
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    tempfile::Builder::new()
        .permissions(mode)
        .tempdir()
        .unwrap()
}

fn describe() -> Ask {
    Ask::Describe {
        session: None,
        path: None,
    }
}

/// Answer every order as the event loop would, until the closure ends it.
fn answer(server: Server, mut step: impl FnMut(Ask, usize) -> Option<Step> + Send + 'static) {
    thread::spawn(move || {
        for n in 0.. {
            let order = loop {
                match server.next() {
                    Some(order) => break order,
                    None => thread::sleep(Duration::from_millis(2)),
                }
            };
            let Some(step) = step(order.ask, n) else {
                return;
            };
            let _ = order.reply.send(step);
        }
    });
}

fn raw(socket: &Path, bytes: &[u8]) -> io::Result<Answer> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(bytes)?;
    receive(&mut stream)
}

#[test]
fn a_command_finds_the_windows_of_its_own_setup_and_removed_ones_are_swept() {
    let dir = private();
    let dir = dir.path().to_owned();
    let gone = dir.join("7.sock");
    drop(UnixListener::bind(&gone).unwrap());
    // A program that another test starts has the socket too until it runs.
    while UnixStream::connect(&gone).is_ok() {
        thread::sleep(Duration::from_millis(2));
    }
    for (id, state) in [(8, "/mine"), (9, "/other")] {
        let server = Server::start_in(&dir, id, None).unwrap();
        answer(server, move |_, _| {
            let state = state.into();
            let window = Window {
                id,
                state,
                ..Window::default()
            };
            Some(Step::Done(Answer::Window(window)))
        });
    }
    assert!(!gone.exists());
    let found = windows_in(&dir, &describe(), "/mine".into()).unwrap();
    assert_eq!(found.windows.iter().map(|w| w.id).collect::<Vec<_>>(), [8]);
    assert!(found.busy.is_empty());
}

#[test]
fn messages_of_another_version_or_size_are_refused_in_words() {
    let dir = private();
    let server = Server::start_in(dir.path(), 3, None).unwrap();
    let socket = dir.path().join("3.sock");
    let refused = |bytes: &[u8]| match raw(&socket, bytes).unwrap() {
        Answer::Refused(reason) => reason,
        other => panic!("{other:?}"),
    };
    let newer = br#"{"version":99,"message":{"New":1}}"#;
    assert!(refused(newer).contains("different versions"));
    refused(b"not json");
    refused(br#"{"version":1,"message":"What"}"#);
    // Only the length is read of a message that is too long.
    let mut stream = UnixStream::connect(&socket).unwrap();
    stream.write_all(&u32::MAX.to_be_bytes()).unwrap();
    let answer: Answer = receive(&mut stream).unwrap();
    assert!(matches!(answer, Answer::Refused(r) if r.contains("too long")));
    drop(server);
    assert!(!socket.exists());
}

#[test]
fn a_thread_scans_the_changes_the_window_asks_for() {
    let dir = private();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    git(&root, &["init", "-q", "repo"]);
    fs::write(repo.join("new"), "text").unwrap();
    let server = Server::start_in(&root, 4, None).unwrap();
    thread::spawn(move || {
        let mut steps = 0;
        while steps < 2 {
            let Some(order) = server.next() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            steps += 1;
            let step = match order.read.report {
                None => Step::Scan(repo.clone(), None),
                Some((root, report)) => {
                    assert_eq!(root, repo);
                    Step::Done(Answer::Shown(report.items.len().to_string()))
                }
            };
            order.reply.send(step).unwrap();
        }
    });
    let sent = serde_json::to_vec(&Sent {
        version: VERSION,
        message: &describe(),
    });
    let answer = raw(&root.join("4.sock"), &sent.unwrap()).unwrap();
    assert_eq!(answer, Answer::Shown("1".into()));
}

#[test]
fn the_nearest_window_is_chosen_and_a_tie_asks_for_a_name() {
    let window = |id, near, knows| Window {
        id,
        near,
        knows,
        layout: (id == 1).then(|| "desk".into()),
        ..Window::default()
    };
    let chosen = |windows: Vec<Window>, name| {
        let busy = vec![50];
        let found = Found { windows, busy };
        found.choose(name).map(|w| w.id).map_err(|e| e.to_string())
    };
    let two = || vec![window(1, None, false), window(2, Some(4), false)];
    assert_eq!(chosen(two(), None), Ok(2));
    assert_eq!(chosen(two(), Some("desk")), Ok(1));
    assert_eq!(chosen(two(), Some("1")), Ok(1));
    assert!(chosen(two(), Some("50")).unwrap_err().contains("answer"));
    assert!(
        chosen(two(), Some("x"))
            .unwrap_err()
            .contains("slc windows")
    );
    let tie = vec![window(1, None, false), window(2, None, false)];
    let error = chosen(tie, None).unwrap_err();
    assert!(
        error.contains("--window") && error.contains("desk"),
        "{error}"
    );
    let known = vec![window(1, None, true), window(2, None, false)];
    assert_eq!(chosen(known, None), Ok(1));
    assert!(chosen(vec![], None).unwrap_err().contains("answer"));
    let none = Found::default().choose(None).unwrap_err().to_string();
    assert!(none.contains("No slc window"), "{none}");
}

/// Answers every question with its number.
fn window_that_answers(dir: &Path, id: u32) {
    let server = Server::start_in(dir, id, None).unwrap();
    answer(server, move |_, _| {
        let window = Window {
            id,
            ..Window::default()
        };
        Some(Step::Done(Answer::Window(window)))
    });
}

#[test]
fn a_stopped_window_does_not_hold_up_the_others() {
    let dir = private();
    // The kernel still takes connections for a process that was stopped.
    let _stopped = [3, 4].map(|id| UnixListener::bind(dir.path().join(format!("{id}.sock"))));
    window_that_answers(dir.path(), 5);
    let start = std::time::Instant::now();
    let found = windows_in(dir.path(), &describe(), OsString::new()).unwrap();
    assert_eq!(found.windows.iter().map(|w| w.id).collect::<Vec<_>>(), [5]);
    assert_eq!(found.busy, [3, 4]);
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "one wait for all"
    );
}

#[test]
fn forty_commands_at_once_are_all_answered() {
    let dir = private();
    window_that_answers(dir.path(), 5);
    let answered = thread::scope(|scope| {
        let ask = || windows_in(dir.path(), &describe(), OsString::new()).unwrap();
        let asked: Vec<_> = (0..40).map(|_| scope.spawn(ask)).collect();
        let found = asked.into_iter().map(|t| t.join().unwrap());
        found.filter(|f| f.windows.len() == 1).count()
    });
    assert_eq!(answered, 40);
}

#[test]
fn a_window_that_closes_while_a_command_waits_is_named() {
    let dir = private();
    let listener = UnixListener::bind(dir.path().join("6.sock")).unwrap();
    let closing = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        receive::<Ask>(&mut stream).unwrap();
    });
    let ask = || ask_in(dir.path(), 6, &describe()).unwrap_err().to_string();
    assert_eq!(ask(), "Window 6 closed before it answered");
    closing.join().unwrap();
    assert_eq!(
        ask(),
        "Window 6 closed before it answered",
        "a stale socket"
    );
}
