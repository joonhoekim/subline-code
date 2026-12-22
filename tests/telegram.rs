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
    /// What the phone sent, by the id of the file.
    files: std::collections::HashMap<String, Vec<u8>>,
    /// While a file is asked for, so that a test can do something meanwhile.
    getting: Duration,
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

    fn write_file(&self, chat: i64, id: &str, bytes: &[u8], extra: Value) {
        let mut phone = self.phone.lock().unwrap();
        phone.files.insert(id.into(), bytes.into());
        drop(phone);
        let mut all = json!({
            "text": null,
            "document": {"file_id": id, "file_name": id, "file_size": bytes.len()},
        });
        for (key, value) in extra.as_object().into_iter().flatten() {
            all[key] = value.clone();
        }
        self.write(chat, "", all);
    }

    /// The calls of one method, as they came.
    fn calls(&self, method: &str) -> Vec<Value> {
        let calls = self.phone.lock().unwrap().calls.clone();
        let calls = calls.into_iter().filter(|(m, _)| m == method);
        calls.map(|(_, body)| body).collect()
    }

    /// The change of message `number` that has this text.
    #[track_caller]
    fn wait_for_edit(&self, number: i64, text: &str) -> Value {
        let mut found = None;
        until(|| {
            let mut edits = self.calls("editMessageText").into_iter();
            found = edits
                .find(|e| e["message_id"] == number && e["text"].as_str().unwrap().contains(text));
            found.is_some()
        });
        found.unwrap()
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
    let path = first.split(' ').nth(1).unwrap();
    let mut stream = stream;
    if let Some(id) = path.strip_prefix(&format!("/file/bot{TOKEN}/documents/")) {
        let (bytes, wait) = {
            let phone = phone.lock().unwrap();
            (phone.files[id].clone(), phone.getting)
        };
        thread::sleep(wait);
        let length = bytes.len();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(&bytes);
        return;
    }
    // A form is kept as it came.
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| {
        let form = String::from_utf8_lossy(&body).into_owned();
        json!({ "form": form })
    });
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
        Some("getFile") => {
            let id = body["file_id"].as_str().unwrap().to_owned();
            // What a service must not be able to make of an address.
            let path = match id.as_str() {
                "astray" => "../bot/getMe?x=\"\noutput = \"astray".into(),
                id => format!("documents/{id}"),
            };
            Some(json!({ "file_id": id, "file_path": path }))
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
        .env("TMPDIR", root)
        .env("SLC_TELEGRAM_SERVER", &telegram.address)
        .args(["telegram"])
        .args(args);
    command
}

fn phone_projects(root: &Path, args: &[&str]) -> String {
    let words = [&["phone", "projects"], args].concat();
    ok(root, &words)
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
    phone_projects(root, &["add", folder, "--agent", "claude"]);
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
        started.is_ok_and(|s| s == "--model=m1\n--permission-mode=manual\n--\nfix it\nno service\n")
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

/// A picture with the place it was taken.
fn taken_here() -> Vec<u8> {
    let xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta exif:GPSLatitude='37,33.99N'/>";
    let length = (xmp.len() as u16 + 2).to_be_bytes();
    let start = [&b"\xff\xd8\xff\xe1"[..], &length, xmp];
    [&start.concat()[..], b"\xff\xda\0\x02drawn\xff\xd9"].concat()
}

#[test]
fn a_file_answers_a_question_without_the_place_it_was_taken() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let telegram = Telegram::start();
    let _server = paired(root, &telegram);
    ok(root, &["ask", "How does it look?", "--later"]);
    let (number, _) = telegram.wait_for("How does it look?");
    let reply = |more: Value| {
        let mut all = json!({"reply_to_message": {"message_id": number}});
        for (key, value) in more.as_object().unwrap() {
            all[key] = value.clone();
        }
        all
    };
    // Of a stranger, of somebody else, too large, cut off and with a wrong path.
    telegram.write_file(9, "stranger.jpg", &taken_here(), reply(json!({})));
    let forwarded = json!({"forward_origin": {"type": "hidden_user"}});
    telegram.write_file(CHAT, "theirs.jpg", &taken_here(), reply(forwarded));
    telegram.wait_for("Forwarded messages are not read");
    let large = json!({"document": {"file_id": "large", "file_size": 20_000_001}});
    telegram.write_file(CHAT, "large", b"", reply(large));
    telegram.wait_for("up to 20 MB");
    telegram.write_file(CHAT, "cut.jpg", &taken_here()[..20], reply(json!({})));
    telegram.wait_for("cannot be removed from it");
    telegram.write_file(CHAT, "astray", b"", reply(json!({})));
    telegram.wait_for("the service named no file");
    // Without a line nobody knows what it is for, which is said once.
    for name in ["one.jpg", "two.jpg"] {
        let album = json!({"media_group_id": "g"});
        telegram.write_file(CHAT, name, &taken_here(), album);
    }
    telegram.wait_for("Of files sent together");
    telegram.write_file(
        CHAT,
        "last",
        &taken_here(),
        reply(json!({
            "caption": "like this",
            "document": {"file_id": "last", "file_name": "../a$(id) b.jpg"},
        })),
    );
    let (_, sent) = telegram.wait_for("Sent: like this '/");
    let sent = sent["text"].as_str().unwrap();
    assert!(sent.ends_with("Where it was taken was removed from the file."));
    // A kind that slc cannot clean says so.
    ok(root, &["ask", "And this?", "--later"]);
    let (number, _) = telegram.wait_for("And this?");
    let other = json!({
        "reply_to_message": {"message_id": number},
        "document": {"file_id": "new.jxl", "file_name": "new.jxl", "mime_type": "image/jxl"},
    });
    telegram.write_file(CHAT, "new.jxl", b"pixels", other);
    telegram.wait_for("may say where it was taken");
    assert_eq!(telegram.count("Of files sent together"), 1);
    let answer = ok(root, &["ask", "wait", "D1", "--timeout", "5"]);
    let path = answer.split_once("like this '").unwrap().1;
    let path = Path::new(path.trim_end().strip_suffix('\'').unwrap());
    assert!(path.ends_with("a$(id) b.jpg"), "{answer}");
    let kept = fs::read(path).unwrap();
    assert_eq!(kept, b"\xff\xd8\xff\xda\0\x02drawn\xff\xd9");
}

#[test]
fn only_files_that_were_named_go_to_paired_chats() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let telegram = Telegram::start();
    let alone = setup(root, &telegram, TOKEN);
    assert!(alone.status.success());
    let report = root.join("a \"b\";type=x,@c.txt");
    fs::write(&report, "the report").unwrap();
    let report = report.to_str().unwrap();
    let fails = |args: &[&str], why: &str| {
        let output = slc(root, &telegram, args).output().unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success() && text.contains(why), "{text}");
    };
    fails(&["send", report], "no chat is paired");
    let _server = paired(root, &telegram);
    fails(&["send"], "name the files");
    fails(&["send", root.to_str().unwrap()], "no regular file");
    // Nothing goes out when one of them cannot.
    fails(&["send", report, "/dev/zero"], "no regular file");
    assert!(telegram.calls("sendDocument").is_empty());
    // A worker's messages go to its lead.
    let from = |key: &str, value: &str| {
        let mut command = slc(root, &telegram, &["send", report]);
        command.env(key, value).output().unwrap()
    };
    let text = "@/etc/hostname <x";
    assert!(done(root, &telegram, &["send", report, "--text", text]).contains("1 chat"));
    let sent = telegram.calls("sendDocument");
    let form = sent[0]["form"].as_str().unwrap();
    assert!(form.contains("the report") && form.contains(text), "{form}");
    assert!(form.contains("name=\"document\"; filename=\"a "), "{form}");
    assert!(!form.contains("Content-Type: x"), "{form}");
    let worker = from("SUBLINE_CODE_TOKEN", "x");
    let told = String::from_utf8_lossy(&worker.stderr).into_owned();
    assert!(
        !worker.status.success() && told.contains("the lead"),
        "{told}"
    );
    assert_eq!(telegram.calls("sendDocument").len(), 1);
    let shot = root.join("shot.png");
    fs::write(&shot, "png").unwrap();
    done(root, &telegram, &["send", shot.to_str().unwrap()]);
    assert_eq!(telegram.calls("sendPhoto").len(), 1);
    let log = done(root, &telegram, &["log"]);
    assert!(
        log.contains("shot.png") && log.contains("  file  "),
        "{log}"
    );
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn one_message_follows_the_agent_and_its_button_stops_only_that_work() {
    use subline_terminal_proto::Activity::{Busy, Idle};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let telegram = Telegram::start();
    let server = paired(root, &telegram);
    fs::create_dir(root.join("lead")).unwrap();
    let named = root.join("lead/claude");
    fs::write(&named, format!("#!/bin/sh\n{}\n", agent("lead", false))).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&named, mode).unwrap();
    shell(root, "lead", &[named.to_str().unwrap()]);
    until(|| root.join("up-lead").exists());
    tell(root, "lead", Idle);
    let id = session(root, "lead").id;
    telegram.write(CHAT, "/sessions", json!({}));
    telegram.wait_for(&format!("{id}  lead"));
    let caption = json!({"caption": format!("/send {id} look")});
    telegram.write_file(CHAT, "shot.jpg", &taken_here(), caption);
    let (number, message) = telegram.wait_for("Typed into lead. Where it was taken was removed");
    assert!(message["reply_markup"].is_null(), "it does not work yet");
    until(|| typed(root, "lead").len() == 1);
    let line = typed(root, "lead").remove(0);
    assert!(
        line.contains("look /") && line.contains("/shot.jpg"),
        "{line}"
    );

    let button = |edit: &Value| {
        let data = &edit["reply_markup"]["inline_keyboard"][0][0]["callback_data"];
        data.as_str().unwrap().to_owned()
    };
    // The button comes once the agent took the line, maybe after the first words.
    let offered = |number: i64| {
        let mut found = None;
        until(|| {
            let edits = telegram.calls("editMessageText").into_iter();
            let mut edits = edits.filter(|e| e["message_id"] == number);
            found = edits.find(|e| e["reply_markup"]["inline_keyboard"] != json!([]));
            found.is_some()
        });
        button(&found.unwrap())
    };
    tell_taken(root, "lead", Busy);
    let stop = offered(number);
    // Another chat, a guess, and a request that the key would answer.
    telegram.press(9, number, &stop);
    telegram.press(CHAT, number, "guess:stop");
    telegram.wait_for("This button is no longer valid");
    let asks = hold(root, "lead", |_| {});
    until(|| !session(root, "lead").permissions.is_empty());
    telegram.press(CHAT, number, &stop);
    telegram.wait_for("Not done: its session waits for a permission");
    drop(asks);
    until(|| session(root, "lead").permissions.is_empty());
    telegram.write(CHAT, &format!("/send {id} then this"), json!({}));
    until(|| typed(root, "lead").len() == 2);
    // The first message ends, and its button with it.
    telegram.wait_for_edit(number, "something else");
    telegram.press(CHAT, number, &stop);
    until(|| telegram.count("no longer valid") == 2);
    // The message about the line that was typed as this one.
    let about = |count: usize| {
        let is = |m: &Value| m["text"].as_str().unwrap().starts_with("Typed into lead");
        let mut found = None;
        until(|| {
            let sent = telegram.sent().into_iter().filter(|(_, m)| is(m));
            found = sent.map(|(number, _)| number).nth(count - 1);
            found.is_some()
        });
        found.unwrap()
    };
    let number = about(2);
    // Until it took this line it may work on what came before.
    let edit = telegram.wait_for_edit(number, "It works.");
    assert_eq!(edit["reply_markup"]["inline_keyboard"], json!([]));
    tell_taken(root, "lead", Busy);
    telegram.press(CHAT, number, &offered(number));
    let over = telegram.wait_for_edit(number, "You stopped it after");
    assert_eq!(over["reply_markup"]["inline_keyboard"], json!([]));
    // The key came once and alone, before the next line.
    telegram.write(CHAT, &format!("/send {id} third"), json!({}));
    until(|| typed(root, "lead").len() == 3);
    let lines = typed(root, "lead");
    assert!(
        lines.iter().all(|l| l.starts_with("\u{1b}[200~")),
        "{lines:?}"
    );
    let stopped = fs::read_to_string(root.join("stopped-lead")).unwrap();
    assert_eq!(stopped, "stopped\n");

    // Somebody at the computer gave it other work: the old button is void.
    let number = about(3);
    // It still works on what came before, so the first words have no button.
    telegram.wait_for_edit(number, "It works.");
    tell_taken(root, "lead", Busy);
    let stop = offered(number);
    tell_taken(root, "lead", Busy);
    telegram.press(CHAT, number, &stop);
    telegram.wait_for_edit(number, "something else");
    telegram.write(CHAT, &format!("/send {id} fourth"), json!({}));
    until(|| typed(root, "lead").len() == 4);
    assert!(!typed(root, "lead")[3].starts_with("\u{1b}\u{1b}"));

    // One that ends by itself, and one the next server finds.
    let number = about(4);
    tell_taken(root, "lead", Busy);
    telegram.wait_for_edit(number, "It works.");
    tell(root, "lead", Idle);
    telegram.wait_for_edit(number, "Done, after");
    telegram.write(CHAT, &format!("/send {id} fifth"), json!({}));
    until(|| typed(root, "lead").len() == 5);
    let number = about(5);
    let state = root.join("state/telegram.json");
    until(|| {
        fs::read_to_string(&state)
            .unwrap()
            .contains("Typed into lead")
    });
    drop(server);
    let _server = Server(slc(root, &telegram, &["serve"]).spawn().unwrap());
    telegram.wait_for_edit(number, "does not follow it any more");
    let log = done(root, &telegram, &["log"]);
    assert!(log.contains("  stop  lead"), "{log}");
    fs::write(root.join("done-lead"), "").unwrap();
}
