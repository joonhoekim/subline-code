//! The phone side against a server on this machine that stands in for Telegram.
mod support;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subline_terminal_proto::{Decision, Question};
use support::*;

const TOKEN: &str = "42:abcdefghijklmnopqrstuvwxyz";
const CHAT: i64 = 5;

#[derive(Default)]
struct Phone {
    updates: Vec<Value>,
    /// Every call but the polls, with its method.
    calls: Vec<(String, Value)>,
    /// It blocked the bot.
    blocked: Option<i64>,
    /// How long the answer to a message takes, which is there at once.
    slow: Duration,
    unanswered: usize,
}

#[derive(Clone)]
struct Telegram {
    address: String,
    phone: Arc<Mutex<Phone>>,
}

impl Telegram {
    fn start() -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        let phone = Arc::new(Mutex::new(Phone::default()));
        let shared = phone.clone();
        thread::spawn(move || {
            for stream in server.incoming() {
                let shared = shared.clone();
                thread::spawn(move || serve(stream.unwrap(), &shared));
            }
        });
        Self { address, phone }
    }

    fn send(&self, update: Value) {
        let mut phone = self.phone.lock().unwrap();
        let mut update = update;
        update["update_id"] = json!(phone.updates.len() + 1);
        phone.updates.push(update);
    }

    fn write(&self, chat: i64, text: &str, extra: Value) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let mut message = json!({
            "chat": {"id": chat, "type": "private"},
            "from": {"id": chat, "first_name": "Ada"},
            "text": text,
            "date": now.as_secs(),
        });
        for (key, value) in extra.as_object().into_iter().flatten() {
            message[key] = value.clone();
        }
        self.send(json!({ "message": message }));
    }

    fn press(&self, chat: i64, message: i64, data: &str) {
        self.send(json!({ "callback_query": {
            "id": "x", "from": {"id": chat}, "data": data,
            "message": {"message_id": message, "chat": {"id": chat, "type": "private"}},
        }}));
    }

    /// The messages sent so far, with their numbers.
    fn sent(&self) -> Vec<(i64, Value)> {
        let phone = self.phone.lock().unwrap();
        let sent = phone
            .calls
            .iter()
            .filter(|(method, _)| method == "sendMessage");
        sent.enumerate()
            .map(|(i, (_, body))| (i as i64 + 1, body.clone()))
            .collect()
    }

    fn count(&self, text: &str) -> usize {
        let has = |m: &Value| m["text"].as_str().unwrap().contains(text);
        self.sent().iter().filter(|(_, m)| has(m)).count()
    }

    #[track_caller]
    fn wait_for(&self, text: &str) -> (i64, Value) {
        let mut found = None;
        until(|| {
            let mut sent = self.sent().into_iter();
            found = sent.find(|(_, m)| m["text"].as_str().unwrap().contains(text));
            found.is_some()
        });
        found.unwrap()
    }
}

fn serve(stream: TcpStream, phone: &Mutex<Phone>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut length) = (String::new(), 0);
    if reader.read_line(&mut first).is_err() {
        return;
    }
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim().to_lowercase();
        if let Some(n) = line.strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        if line.is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    let path = first.split(' ').nth(1).unwrap();
    let method = path.strip_prefix(&format!("/bot{TOKEN}/"));
    let result = match method {
        None => None,
        Some("getMe") => Some(json!({"username": "ada_bot"})),
        Some("getUpdates") => {
            let offset = body["offset"].as_i64().unwrap().max(1) as usize;
            // A short wait, so that the test does not depend on the poll.
            let end = Instant::now() + Duration::from_millis(200);
            loop {
                let updates = phone.lock().unwrap().updates.clone();
                let new: Vec<_> = updates.into_iter().skip(offset - 1).collect();
                if !new.is_empty() || Instant::now() > end {
                    break Some(json!(new));
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        Some(_)
            if body["chat_id"]
                .as_i64()
                .is_some_and(|c| phone.lock().unwrap().blocked == Some(c)) =>
        {
            None
        }
        Some(method) => {
            let mut now = phone.lock().unwrap();
            now.calls.push((method.into(), body));
            let sent = now.calls.iter().filter(|(m, _)| m == "sendMessage");
            let count = sent.count();
            now.unanswered += 1;
            let slow = now.slow;
            drop(now);
            thread::sleep(slow);
            phone.lock().unwrap().unanswered -= 1;
            Some(json!({"message_id": count}))
        }
    };
    // Of a wrong token, or of a chat that blocked the bot.
    let code = if method.is_none() { 401 } else { 403 };
    let answer = match result {
        Some(result) => json!({"ok": true, "result": result}),
        None => json!({"ok": false, "error_code": code, "description": "Refused"}),
    }
    .to_string();
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn slc(root: &Path, telegram: &Telegram, args: &[&str]) -> std::process::Command {
    let mut command = isolated(root, env!("CARGO_BIN_EXE_subline-code"));
    // Agents of a test come first.
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", root.join("bin").display());
    command
        .env("PATH", path)
        .env("INVOCATION_ID", "of the service")
        .env("SLC_TELEGRAM_SERVER", &telegram.address)
        .args(["telegram"])
        .args(args);
    command
}

fn done(root: &Path, telegram: &Telegram, args: &[&str]) -> String {
    let output = slc(root, telegram, args).output().unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn setup(root: &Path, telegram: &Telegram, token: &str) -> std::process::Output {
    let mut child = slc(root, telegram, &["setup"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(token.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn code(root: &Path, telegram: &Telegram) -> String {
    let shown = done(root, telegram, &["pair"]);
    let code = shown.lines().find_map(|l| l.trim().strip_prefix("/pair "));
    code.unwrap().to_owned()
}

/// A bot with one paired chat, and the running server.
fn paired(root: &Path, telegram: &Telegram) -> Server {
    let output = setup(root, telegram, &format!("{TOKEN}\n"));
    assert!(output.status.success(), "{output:?}");
    let log = fs::File::create(root.join("serve.log")).unwrap();
    let server = slc(root, telegram, &["serve"]).stderr(log).spawn().unwrap();
    let server = Server(server);
    until(|| {
        let log = fs::read_to_string(root.join("serve.log")).unwrap();
        log.contains("listening as @ada_bot")
    });
    let code = code(root, telegram);
    // Strangers get no answer, not even with a guess.
    telegram.write(9, "/waiting", json!({}));
    telegram.write(9, "/pair GUESS", json!({}));
    // Everybody who opens the bot sends this, which is no guess.
    for _ in 0..5 {
        telegram.write(9, "/start", json!({}));
    }
    telegram.write(CHAT, &format!("/pair {code}"), json!({}));
    telegram.wait_for("This chat is paired");
    // The code was for one chat.
    telegram.write(9, &format!("/pair {code}"), json!({}));
    server
}

#[test]
fn a_question_is_answered_once_from_the_paired_phone_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let telegram = Telegram::start();
    let _server = paired(root, &telegram);
    // Another paired chat does not keep the first from hearing.
    telegram.write(4, &format!("/pair {}", code(root, &telegram)), json!({}));
    until(|| done(root, &telegram, &["status"]).contains("Chat  4"));
    until(|| telegram.sent().iter().any(|(_, m)| m["chat_id"] == 4));
    telegram.phone.lock().unwrap().blocked = Some(4);
    let ask = [
        "ask",
        "Which tab?",
        "--option",
        "Left",
        "--option",
        "Right",
        "--later",
    ];
    ok(root, &ask);
    let (number, message) = telegram.wait_for("Which tab?");
    assert_eq!(message["chat_id"], CHAT);
    let rows = &message["reply_markup"]["inline_keyboard"];
    assert_eq!(rows.as_array().unwrap().len(), 3, "{rows}");
    let data = rows[1][0]["callback_data"].as_str().unwrap();
    // Another chat with the same button.
    telegram.press(9, number, data);
    telegram.press(CHAT, number, data);
    telegram.wait_for("Sent: Right");
    assert!(ok(root, &["ask", "wait", "D1", "--timeout", "5"]).ends_with("answered\nRight"));
    telegram.press(CHAT, number, data);
    telegram.wait_for("no longer valid");

    ok(root, &["ask", "And why?", "--later"]);
    let (number, _) = telegram.wait_for("And why?");
    let reply = json!({"reply_to_message": {"message_id": number}});
    let mut forwarded = reply.clone();
    forwarded["forward_origin"] = json!({"type": "hidden_user"});
    telegram.write(CHAT, "of somebody else", forwarded);
    telegram.wait_for("Forwarded messages are not read");
    telegram.write(CHAT, "/etc/because", reply.clone());
    telegram.wait_for("Sent: /etc/because");
    telegram.write(CHAT, "again", reply);
    telegram.wait_for("takes no answer any more");
    assert!(ok(root, &["ask", "wait", "D2"]).ends_with("/etc/because"));
    assert!(telegram.sent().iter().all(|(_, m)| m["chat_id"] != 9));
    let log = done(root, &telegram, &["log"]);
    assert!(log.contains("answer") && log.contains("because"), "{log}");
}

#[test]
fn the_token_is_kept_from_arguments_output_and_wrong_setups() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let telegram = Telegram::start();
    for wrong in ["", "no token", "42:zyxwvutsrqponmlkjihgfedcba"] {
        let output = setup(root, &telegram, wrong);
        assert!(!output.status.success(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(wrong.is_empty() || !text.contains(wrong), "{text}");
    }
    let refused = slc(root, &telegram, &["setup", TOKEN]).output().unwrap();
    assert!(!refused.status.success());
    let server = paired(root, &telegram);
    let pid = server.0.id();
    // The poll runs a program all the time, and its arguments are public.
    let mut seen = false;
    until(|| {
        let list = isolated(root, "ps")
            .args(["-eo", "ppid,args"])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        assert!(!list.contains(TOKEN));
        let own = pid.to_string();
        let mut children = list
            .lines()
            .filter(|l| l.split_whitespace().next() == Some(&own));
        seen |= children.any(|l| l.contains("curl"));
        seen
    });
    for args in [&["status"][..], &["log"]] {
        assert!(!done(root, &telegram, args).contains(TOKEN));
    }
    assert!(
        !fs::read_to_string(root.join("serve.log"))
            .unwrap()
            .contains(TOKEN)
    );
    // One server at a time, and the bot stays while it runs.
    for args in [&["serve"][..], &["remove"]] {
        assert!(
            !slc(root, &telegram, args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    drop(server);
    done(root, &telegram, &["remove"]);
    assert!(done(root, &telegram, &["status"]).contains("No bot"));
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn the_phone_types_only_into_an_agent_and_starts_only_what_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let telegram = Telegram::start();
    // A program named claude that writes down what it is asked.
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" \"${INVOCATION_ID-no service}\" > started\nuntil [ -e end ]; do sleep 0.05; done\n",
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&fake, mode).unwrap();
    let _server = paired(root, &telegram);

    shell(
        root,
        "plain",
        &["sh", "-c", "until [ -e end ]; do sleep 0.05; done"],
    );
    session(root, "plain");
    // An agent that ended, whose report is still there, and a shell now.
    let shell_now = format!(
        "exec sh -c '{}'",
        agent("left", false).replace('\'', "'\\''")
    );
    shell(root, "left", &["sh", "-c", &shell_now]);
    until(|| root.join("up-left").exists());
    tell(root, "left", subline_terminal_proto::Activity::Idle);
    // One in front, under the name of an agent.
    fs::create_dir(root.join("lead")).unwrap();
    let named = root.join("lead/claude");
    fs::write(&named, format!("#!/bin/sh\n{}\n", agent("lead", false))).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&named, mode).unwrap();
    shell(root, "lead", &[named.to_str().unwrap()]);
    until(|| root.join("up-lead").exists());
    let left = session(root, "left").id;
    let lead = session(root, "lead").id;
    telegram.write(CHAT, &format!("/send {lead} blind"), json!({}));
    telegram.wait_for("send /sessions first");
    telegram.write(CHAT, "/sessions", json!({}));
    telegram.wait_for(&format!("{lead}  lead"));
    telegram.write(CHAT, &format!("/send {left} rm -rf x"), json!({}));
    telegram.wait_for("the agent is not in front");
    telegram.write(CHAT, &format!("/send {lead} early"), json!({}));
    telegram.wait_for("does not report what it does");
    telegram.write(CHAT, &format!("/send {lead} !rm -rf x"), json!({}));
    telegram.wait_for("would run as a command");
    tell(root, "lead", subline_terminal_proto::Activity::Idle);
    let asks = hold(root, "lead", |_| {});
    until(|| !session(root, "lead").permissions.is_empty());
    telegram.write(CHAT, &format!("/send {lead} 1"), json!({}));
    telegram.wait_for("Not done: its session waits for a permission");
    drop(asks);
    until(|| session(root, "lead").permissions.is_empty());
    assert!(typed(root, "lead").is_empty() && typed(root, "left").is_empty());
    telegram.wait_for(&format!("{lead}  lead"));
    telegram.write(CHAT, &format!("/send {lead} go on\nplease"), json!({}));
    telegram.wait_for("Typed into lead");
    until(|| !typed(root, "lead").is_empty());
    let line = typed(root, "lead");
    assert!(
        line.len() == 1 && line[0].contains("go on please"),
        "{line:?}"
    );

    telegram.write(CHAT, "/new 1 fix it", json!({}));
    telegram.wait_for("no such project");
    let folder = root.to_str().unwrap();
    done(
        root,
        &telegram,
        &["projects", "add", folder, "--agent", "claude"],
    );
    telegram.write(CHAT, "/new 1 blind", json!({}));
    telegram.wait_for("send /projects first");
    telegram.write(CHAT, "/projects", json!({}));
    telegram.wait_for("/new NUMBER TEXT starts");
    telegram.write(CHAT, "/new 1 late", json!({"date": 1}));
    telegram.wait_for("did not listen");
    // Its model counts there too, and a mode that asks nothing does not.
    let defaults = root.join("config/slc/defaults.toml");
    fs::create_dir_all(defaults.parent().unwrap()).unwrap();
    let text = "[agents.claude]\nmodel = \"m1\"\npermissions = \"skip\"\n";
    fs::write(defaults, text).unwrap();
    telegram.write(CHAT, "/new 1 fix it", json!({}));
    telegram.wait_for("claude started in");
    until(|| {
        let started = fs::read_to_string(root.join("started"));
        started.is_ok_and(|s| s == "--model=m1\n--\nfix it\nno service\n")
    });
    fs::write(root.join("done-lead"), "").unwrap();
    fs::write(root.join("end"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_permission_is_answered_from_the_phone_only_where_the_user_turned_it_on() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let telegram = Telegram::start();
    let _server = paired(root, &telegram);
    let wait = "until [ -e end ]; do sleep 0.05; done";
    shell(root, "one", &["sh", "-c", wait]);
    let button = |message: &Value, row: usize| {
        let data = &message["reply_markup"]["inline_keyboard"][row][0]["callback_data"];
        data.as_str().unwrap().to_owned()
    };

    let quiet = hold(root, "one", |_| {});
    let (_, message) = telegram.wait_for("waits for a permission");
    assert!(message["reply_markup"].is_null());
    assert!(
        !telegram
            .sent()
            .iter()
            .any(|(_, m)| m["text"].as_str().unwrap().contains("make"))
    );
    drop(quiet);

    done(root, &telegram, &["permissions", "on"]);
    let mut held = hold(root, "one", |_| {});
    let (number, message) = telegram.wait_for("make clean");
    let text = message["text"].as_str().unwrap();
    assert!(
        text.contains("u{202e}") && !text.contains('\u{202e}'),
        "{text}"
    );
    // Once, the agent's lasting choice, deny.
    let allow = button(&message, 0);
    let reply = json!({"reply_to_message": {"message_id": number}});
    telegram.write(CHAT, "sure", reply);
    telegram.wait_for("Press a button");
    telegram.press(9, number, &allow);
    telegram.press(CHAT, number, &allow);
    telegram.press(CHAT, number, &allow);
    assert_eq!(decided(&mut held), Decision::Allow);
    telegram.wait_for("Sent: Allow this once");
    telegram.wait_for("no longer valid");

    let mut held = hold(root, "one", |asked| {
        asked.input = r#"{"command":"second"}"#.into()
    });
    let (number, _) = telegram.wait_for("second");
    let reply = json!({"reply_to_message": {"message_id": number}});
    telegram.write(CHAT, "Deny use the other folder", reply);
    assert_eq!(
        decided(&mut held),
        Decision::Deny("use the other folder".into())
    );

    // Over before the press, and turned off before the press.
    let gone = hold(root, "one", |asked| {
        asked.input = r#"{"command":"third"}"#.into()
    });
    let (number, message) = telegram.wait_for("third");
    drop(gone);
    until(|| session(root, "one").permissions.is_empty());
    telegram.press(CHAT, number, &button(&message, 0));
    telegram.wait_for("Not done: the request is over");
    let _held = hold(root, "one", |asked| {
        asked.input = r#"{"command":"fourth"}"#.into()
    });
    let (number, message) = telegram.wait_for("fourth");
    done(root, &telegram, &["permissions", "off"]);
    telegram.press(CHAT, number, &button(&message, 0));
    telegram.wait_for("was turned off after this message");
    assert_eq!(session(root, "one").permissions.len(), 1);
    done(root, &telegram, &["permissions", "on"]);

    // Off and on again voids what was sent before.
    telegram.write(CHAT, "/waiting", json!({}));
    let fresh = |count| telegram.count("fourth") == count;
    until(|| fresh(2));
    let (number, message) = telegram
        .sent()
        .into_iter()
        .rfind(|(_, m)| m["text"].as_str().unwrap().contains("fourth"))
        .unwrap();
    done(root, &telegram, &["permissions", "off"]);
    done(root, &telegram, &["permissions", "on"]);
    telegram.press(CHAT, number, &button(&message, 0));
    until(|| telegram.count("was turned off after this message") == 2);
    assert_eq!(session(root, "one").permissions.len(), 1);

    let long = format!(r#"{{"command":"{}"}}"#, "x".repeat(60_000));
    let _long = hold(root, "one", |asked| asked.input = long);
    telegram.wait_for("too long to judge here");
    let _several = hold(root, "one", |asked| {
        let question = Question {
            text: "Which of these?".into(),
            header: String::new(),
            options: vec![],
            several: false,
            other: true,
        };
        asked.questions = vec![question.clone(), question];
    });
    let (_, message) = telegram.wait_for("Answer these questions on the computer");
    assert!(message["reply_markup"].is_null());
    let log = done(root, &telegram, &["log"]);
    assert!(
        log.contains("Bash: make clean") && log.contains("not done"),
        "{log}"
    );
    fs::write(root.join("end"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_hot_restart_of_the_daemon_sends_nothing_twice_and_keeps_the_buttons() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let telegram = Telegram::start();
    let _server = paired(root, &telegram);
    done(root, &telegram, &["permissions", "on"]);
    shell(
        root,
        "one",
        &["sh", "-c", "until [ -e end ]; do sleep 0.05; done"],
    );
    let first = hold(root, "one", |_| {});
    let (number, message) = telegram.wait_for("make clean");
    let id = session(root, "one").permissions[0];
    hot_restart(root);
    drop(first);
    // Another session's request is seen before the hook of the first is back.
    shell(
        root,
        "two",
        &["sh", "-c", "until [ -e end ]; do sleep 0.05; done"],
    );
    let _second = hold(root, "two", |asked| {
        asked.input = r#"{"command":"second"}"#.into()
    });
    telegram.wait_for("second");
    let mut held = hold_again(root, "one", Some(id), |_| {});
    let _third = hold(root, "two", |asked| {
        asked.input = r#"{"command":"third"}"#.into()
    });
    telegram.wait_for("third");
    assert_eq!(telegram.count("make clean"), 1);
    let data = &message["reply_markup"]["inline_keyboard"][0][0]["callback_data"];
    telegram.press(CHAT, number, data.as_str().unwrap());
    assert_eq!(decided(&mut held), Decision::Allow);
    fs::write(root.join("end"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_message_counts_from_the_moment_it_is_on_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let telegram = Telegram::start();
    let _server = paired(root, &telegram);
    done(root, &telegram, &["permissions", "on"]);
    shell(
        root,
        "one",
        &["sh", "-c", "until [ -e end ]; do sleep 0.05; done"],
    );
    // The phone has a message before the server hears that it was sent.
    telegram.phone.lock().unwrap().slow = Duration::from_secs(1);
    ok(root, &["ask", "Which?", "--later"]);
    let (number, _) = telegram.wait_for("Which?");
    let reply = json!({"reply_to_message": {"message_id": number}});
    telegram.write(CHAT, "at once", reply);
    telegram.wait_for("Sent: at once");

    let _held = hold(root, "one", |_| {});
    let (number, message) = telegram.wait_for("make clean");
    done(root, &telegram, &["permissions", "off"]);
    done(root, &telegram, &["permissions", "on"]);
    until(|| telegram.phone.lock().unwrap().unanswered == 0);
    let data = &message["reply_markup"]["inline_keyboard"][0][0]["callback_data"];
    telegram.press(CHAT, number, data.as_str().unwrap());
    telegram.wait_for("was turned off after this message");
    assert_eq!(session(root, "one").permissions.len(), 1);
    fs::write(root.join("end"), "").unwrap();
}
