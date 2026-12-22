//! Made-up records in folders of their own.
use super::{
    files::Roots,
    price::Prices,
    query::{self, Filter, Found, Sum},
    scan::{Tokens, Who},
    state::{By, arrange, total, unpriced},
    store::{self, Store},
    update::{self, Outcome, Progress, TEXT},
};
use crate::transcript::Kind;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, SystemTime},
};

const DAY: u64 = 86_400_000;

struct Machine {
    home: tempfile::TempDir,
    roots: Roots,
    limit: u64,
    words: bool,
}

impl Machine {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        let roots = Roots {
            claude: vec![at("claude")],
            codex: Some(at("codex")),
            gemini: Some(at("gemini")),
            opencode: Some(at("opencode.db")),
        };
        Self {
            home,
            roots,
            limit: TEXT,
            words: true,
        }
    }

    fn index(&self) -> PathBuf {
        self.home.path().join("state/conversations")
    }

    fn record(&self, name: &str, lines: &[Value]) -> PathBuf {
        let path = self.home.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, text).unwrap();
        path
    }

    fn update(&self) -> Outcome {
        let progress = Progress::default();
        update::update(
            &self.index(),
            self.words,
            &self.roots,
            self.limit,
            &progress,
        )
        .unwrap()
    }

    fn store(&self) -> Store {
        Store::open(&self.index(), self.words).unwrap()
    }

    fn search(&self, words: &str) -> Found {
        self.search_by(words, &Filter::default())
    }

    fn search_by(&self, words: &str, filter: &Filter) -> Found {
        query::search(&self.store(), words, filter, 100).unwrap()
    }

    fn texts(&self, words: &str) -> Vec<String> {
        let hits = self.search(words).hits.into_iter();
        hits.map(|h| format!("{}[{}]{}", h.before, h.matched, h.after))
            .collect()
    }

    fn total(&self) -> Sum {
        total(&self.groups(&Filter::default()))
    }

    fn groups(&self, filter: &Filter) -> std::collections::BTreeMap<query::Group, Sum> {
        query::tokens(&self.store(), filter, &Prices::built_in()).unwrap()
    }
}

fn append(path: &Path, text: &str) {
    let mut file = File::options().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn age(path: &Path, days: u64) {
    let time = SystemTime::now() - Duration::from_millis(days * DAY);
    let file = File::options().append(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

/// A message of Claude Code on a day of December.
fn asks(day: u32, text: &str) -> Value {
    json!({"type": "user", "cwd": "/made/up", "sessionId": "s",
        "timestamp": format!("2026-12-{day:02}T12:00:00.000Z"),
        "message": {"role": "user", "content": text}})
}

fn says(day: u32, id: &str, text: &str) -> Value {
    json!({"type": "assistant", "cwd": "/made/up", "requestId": format!("r{id}"),
        "timestamp": format!("2026-12-{day:02}T12:00:01.000Z"),
        "message": {"id": id, "model": "claude-opus-5-6",
            "content": [{"type": "text", "text": text}],
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 1000,
                "cache_creation_input_tokens": 300,
                "cache_creation": {"ephemeral_1h_input_tokens": 100}, "output_tokens": 50}}})
}

fn claude(name: &str) -> String {
    format!("claude/projects/-made-up/{name}.jsonl")
}

#[test]
fn words_of_both_sides_are_found_with_their_place() {
    let m = Machine::new();
    let output = json!({"type": "user", "cwd": "/made/up", "toolUseResult": {"stdout": "x"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "t",
            "content": "secretive output"}]}});
    let lines = [
        asks(1, "Why does the file_lock fail?"),
        says(1, "a", "The Lock is held\nby another   daemon."),
        output,
        asks(2, "그러면 파일잠금을 고쳐줘"),
    ];
    let path = m.record(&claude("one"), &lines);
    assert_eq!(m.update(), Outcome::Done(true));
    assert_eq!(
        m.texts("lock"),
        [
            "The [Lock] is held by another daemon.",
            "Why does the file_[lock] fail?"
        ]
    );
    // All words, the start of a word, a phrase and a part of a Korean word.
    assert_eq!(m.texts("daemon held").len(), 1);
    assert_eq!(m.texts("daem").len(), 1);
    assert_eq!(m.texts("aemon").len(), 0);
    assert_eq!(m.texts("\"another daemon\"").len(), 1);
    assert_eq!(m.texts("\"daemon another\"").len(), 0);
    assert_eq!(m.texts("잠금"), ["그러면 파일[잠금]을 고쳐줘"]);
    assert_eq!(m.texts("secretive").len(), 0);
    // Signs that mean something to the index are only text.
    for words in ["\"", "AND OR (", "lock*) NEAR(", "text:lock", "--", "'"] {
        m.search(words);
    }
    let hit = &m.search("잠금").hits[0];
    let start: usize = lines[..3].iter().map(|l| l.to_string().len() + 1).sum();
    assert_eq!((hit.at, hit.who), (start as u64, Who::User));
    let of = &m.search("잠금").conversations[0];
    assert_eq!((of.path.clone(), of.kind), (path, Kind::Claude));
    assert_eq!(of.title.as_deref(), Some("Why does the file_lock fail?"));
    assert_eq!(of.project, "/made/up");
}

#[test]
fn a_record_that_grows_is_read_from_where_it_ended() {
    let m = Machine::new();
    let path = m.record(&claude("one"), &[asks(1, "alpha")]);
    m.update();
    assert_eq!(m.update(), Outcome::Done(false));
    let line = asks(2, "beta").to_string();
    append(&path, &line[..20]);
    m.update();
    assert_eq!(m.texts("beta").len(), 0);
    append(&path, &format!("{}\n", &line[20..]));
    m.update();
    assert_eq!(m.texts("beta").len(), 1);
    assert_eq!(m.texts("alpha").len(), 1);
    // Another record under the same name, then none.
    let other = m.record(
        &claude("other"),
        &[asks(1, "gamma and much more than before")],
    );
    fs::rename(other, &path).unwrap();
    m.update();
    assert_eq!((m.texts("alpha").len(), m.texts("gamma").len()), (0, 1));
    // The same file, written again from the start.
    let again: Vec<_> = (0..9).map(|i| asks(1, &format!("delta {i}"))).collect();
    m.record(&claude("one"), &again);
    m.update();
    assert_eq!((m.texts("gamma").len(), m.texts("delta").len()), (0, 9));
    fs::remove_file(&path).unwrap();
    m.update();
    assert_eq!(m.search("").conversations.len(), 0);
    assert_eq!(m.total(), Sum::default());
}

#[test]
fn a_repeated_request_and_a_copied_message_count_once() {
    let m = Machine::new();
    let first = [asks(1, "alpha"), says(1, "a", "one"), says(1, "a", "two")];
    m.record(&claude("one"), &first);
    // The conversation was continued in a new record that repeats it.
    let mut second = first.to_vec();
    second.push(says(2, "b", "three"));
    m.record(&claude("two"), &second);
    // What a helper used counts, and its words are not the user's.
    let mut helper = says(2, "c", "helper words");
    helper["isSidechain"] = true.into();
    m.record(
        "claude/projects/-made-up/one/subagents/agent-1.jsonl",
        &[helper],
    );
    m.update();
    let sum = m.total();
    assert_eq!(sum.requests, 3);
    let one = Tokens {
        input: 10,
        cached: 1000,
        write: 200,
        write_long: 100,
        output: 50,
    };
    let mut three = one;
    three.add(&one);
    three.add(&one);
    assert_eq!(sum.tokens, three);
    let price = 3.0 * (10.0 * 4.0 + 1000.0 * 0.2 + 200.0 * 5.0 + 100.0 * 8.0 + 50.0 * 20.0) / 1e6;
    assert!((sum.cost - price).abs() < 1e-9, "{sum:?}");
    assert_eq!(m.search("alpha").total, 1);
    assert_eq!(m.search("helper").total, 0);
}

fn codex(id: &str, lines: &[Value]) -> Vec<Value> {
    let meta = json!({"type": "session_meta", "timestamp": "2026-12-03T12:00:00Z",
        "payload": {"id": id, "cwd": "/made/up", "source": "cli", "model_provider": "openai"}});
    [&[meta], lines].concat()
}

fn context(turn: &str) -> Value {
    json!({"type": "turn_context", "payload": {"turn_id": turn, "model": "gpt-6.2-sol"}})
}

fn counts(time: &str, total: u64, last: u64) -> Value {
    let usage = |n: u64| {
        json!({"input_tokens": n, "cached_input_tokens": n / 2, "output_tokens": n / 10,
            "total_tokens": n + n / 10})
    };
    json!({"type": "event_msg", "timestamp": time, "payload": {"type": "token_count",
        "info": {"total_token_usage": usage(total), "last_token_usage": usage(last)}}})
}

#[test]
fn a_split_codex_conversation_counts_the_common_part_once() {
    let m = Machine::new();
    let day = "codex/sessions/2026/12/03/rollout-2026-12-03T12-00-00-";
    let (a, b) = ("2026-12-03T12:00:01Z", "2026-12-04T12:00:01Z");
    let nothing = json!({"type": "event_msg", "payload": {"type": "token_count", "info": null}});
    let common = [
        context("t1"),
        counts(a, 1000, 1000),
        counts(a, 1000, 1000),
        nothing,
    ];
    m.record(&format!("{day}1.jsonl"), &codex("1", &common));
    // The copy has times of its own and the same turns.
    let copy = [
        context("t1"),
        counts(b, 1000, 1000),
        context("t2"),
        counts(b, 3000, 2000),
    ];
    m.record(&format!("{day}2.jsonl"), &codex("2", &copy));
    m.update();
    let sum = m.total();
    assert_eq!((sum.requests, sum.tokens.read()), (2, 3000));
    assert_eq!((sum.tokens.input, sum.tokens.cached), (1500, 1500));
    let price = (1500.0 * 2.0 + 1500.0 * 0.1 + 300.0 * 10.0) / 1e6;
    assert!((sum.cost - price).abs() < 1e-9);
    let days = arrange(&m.groups(&Filter::default()), By::Day);
    assert_eq!(days.len(), 2, "{days:?}");
    assert_eq!((days[0].1.requests, days[1].1.requests), (1, 1));
}

#[test]
fn an_unknown_model_has_no_price_and_a_long_request_another() {
    let prices = Prices::built_in();
    let tokens = |input| Tokens {
        input,
        ..Tokens::default()
    };
    let cost = |model: &str, day: &str, input| prices.cost(model, day, &tokens(input));
    let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-9);
    assert!(near(cost("claude-opus-5-6", "2026-12-01", 1_000_000), 4.0));
    assert!(near(
        cost("claude-haiku-4-5-20251001", "2026-12-01", 1_000_000),
        1.0
    ));
    assert!(near(
        cost("claude-opus-5-6[1m]", "2026-12-01", 1_000_000),
        4.0
    ));
    for unknown in [
        "claude-opus-9",
        "claude-opus-5-6-mini",
        "other/gpt-5.5",
        "",
        "20251001",
    ] {
        assert_eq!(cost(unknown, "2026-12-01", 10), None, "{unknown}");
    }
    assert!(near(cost("gpt-5.5", "2026-12-01", 272_000), 1.36));
    assert!(near(cost("gpt-5.5", "2026-12-01", 272_001), 2.72001));
    assert!(near(
        cost("gemini-3.8-flash", "2026-12-31", 1_000_000),
        0.75
    ));
    assert!(near(cost("gemini-3.8-flash", "2027-01-01", 1_000_000), 1.5));
    // It has no price for what it read from a cache.
    let cached = Tokens {
        cached: 5,
        ..Tokens::default()
    };
    assert_eq!(prices.cost("gpt-5.5-pro", "2026-12-01", &cached), None);

    let m = Machine::new();
    let mut other = says(1, "a", "one");
    other["message"]["model"] = "made-up-model".into();
    m.record(&claude("one"), &[other, says(1, "b", "two")]);
    m.update();
    let groups = m.groups(&Filter::default());
    assert_eq!(unpriced(&groups), ["made-up-model"]);
    assert_eq!((total(&groups).requests, total(&groups).unpriced), (2, 1));
}

#[test]
fn the_other_agents_are_read_too() {
    let m = Machine::new();
    let chats = "gemini/tmp/made-up/chats";
    m.record(
        &format!("{chats}/session-2026-12-01T10-00-0b1c2d3e.jsonl"),
        &[
            json!({"sessionId": "g1", "projectHash": "h", "kind": "main"}),
            json!({"id": "u", "timestamp": "2026-12-01T10:00:00Z", "type": "user",
                "content": "Paint the shed"}),
            json!({"id": "a", "timestamp": "2026-12-01T10:00:09Z", "type": "gemini",
                "content": "Painted", "model": "gemini-3.8-flash",
                "tokens": {"input": 100, "cached": 40, "output": 5, "thoughts": 3, "tool": 2}}),
        ],
    );
    fs::write(
        m.home.path().join("gemini/tmp/made-up/.project_root"),
        "/made/up\n",
    )
    .unwrap();
    let db = rusqlite::Connection::open(m.home.path().join("opencode.db")).unwrap();
    db.execute_batch(
        r#"CREATE TABLE session_v2(id TEXT, parent_id TEXT, directory TEXT,
            time_created INT, time_updated INT);
        CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT, seq INT,
            time_created INT, time_updated INT, data TEXT);
        INSERT INTO session_v2 VALUES('ses_1', NULL, '/made/up', 1000, 2000);
        INSERT INTO session_v2 VALUES('ses_2', NULL, '/made/up', 5000, 6000);
        INSERT INTO session_message VALUES('m1', 'ses_1', 'user', 1, 1001, 1001,
            '{"text": "Mow the lawn"}');
        INSERT INTO session_message VALUES('m2', 'ses_1', 'assistant', 2, 1002, 1002,
            '{"model": {"id": "x", "providerID": "shop"}, "cost": 0.5,
            "tokens": {"input": 7, "output": 1, "reasoning": 1, "cache": {"read": 2, "write": 3}}}');
        INSERT INTO session_message VALUES('m3', 'ses_2', 'assistant', 1, 1002, 1002,
            '{"model": {"id": "x", "providerID": "shop"}, "cost": 0.5,
            "tokens": {"input": 7, "output": 1, "reasoning": 1, "cache": {"read": 2, "write": 3}}}');"#,
    )
    .unwrap();
    m.update();
    assert_eq!(m.texts("shed"), ["Paint the [shed]"]);
    assert_eq!(m.texts("lawn"), ["Mow the [lawn]"]);
    let found = m.search("shed");
    let of = &found.conversations[0];
    assert_eq!(
        (of.id.as_deref(), of.project.as_str()),
        (Some("g1"), "/made/up")
    );
    assert_eq!(
        m.search("lawn").conversations[0].id.as_deref(),
        Some("ses_1")
    );
    let models = arrange(&m.groups(&Filter::default()), By::Model);
    let shop = &models.iter().find(|(n, _)| n == "shop/x").unwrap().1;
    // The second conversation was split off and repeats the request.
    assert_eq!((shop.requests, shop.cost), (1, 0.5));
    assert_eq!((shop.tokens.read(), shop.tokens.output), (12, 2));
    let flash = &models
        .iter()
        .find(|(n, _)| n.starts_with("gemini"))
        .unwrap()
        .1;
    assert_eq!((flash.tokens.input, flash.tokens.cached), (62, 40));
    assert_eq!(flash.tokens.output, 8);
}

#[test]
fn filters_leave_out_other_agents_projects_and_days() {
    let m = Machine::new();
    let main = m.home.path().join("code/main");
    let linked = m.home.path().join("code/linked");
    fs::create_dir_all(main.join(".git/worktrees/linked")).unwrap();
    fs::create_dir_all(&linked).unwrap();
    let git = format!("gitdir: {}/.git/worktrees/linked\n", main.display());
    fs::write(linked.join(".git"), git).unwrap();
    let within = |folder: &Path, mut record: Value| {
        record["cwd"] = folder.to_str().into();
        record
    };
    m.record(&claude("one"), &[within(&linked, asks(1, "alpha one"))]);
    m.record(&claude("two"), &[asks(5, "alpha two")]);
    m.update();
    let project = Filter {
        project: Some(main.clone()),
        ..Filter::default()
    };
    let found = m.search_by("alpha", &project);
    assert_eq!(found.total, 1);
    assert_eq!(found.conversations[0].project, main.to_str().unwrap());
    let day = |text: &str| text.parse::<jiff::Timestamp>().unwrap().as_millisecond() as u64;
    let late = Filter {
        since: Some(day("2026-12-03T00:00:00Z")),
        ..Filter::default()
    };
    assert_eq!(m.search_by("alpha", &late).hits[0].after, " two");
    let early = Filter {
        until: late.since,
        ..Filter::default()
    };
    assert_eq!(m.search_by("alpha", &early).hits[0].after, " one");
    let agent = Filter {
        agent: Some(Kind::Codex),
        ..Filter::default()
    };
    assert_eq!(m.search_by("alpha", &agent).total, 0);
}

#[test]
fn a_damaged_an_old_and_a_deleted_index_are_built_again() {
    use std::os::unix::fs::PermissionsExt;
    let m = Machine::new();
    m.record(&claude("one"), &[asks(1, "alpha")]);
    m.update();
    let file = m.index().join("index.db");
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&m.index()), mode(&file)), (0o700, 0o600));
    fs::write(
        &file,
        "this is no database, and it is long enough to be noticed",
    )
    .unwrap();
    m.update();
    assert_eq!(m.texts("alpha").len(), 1);
    m.store()
        .db
        .pragma_update(None, "user_version", 99)
        .unwrap();
    m.update();
    assert_eq!(m.texts("alpha").len(), 1);
    assert!(store::clear(&m.index()).unwrap() > 0);
    assert!(!store::exists(&m.index()));
    assert_eq!(store::clear(&m.index()).unwrap(), 0);
    m.update();
    assert_eq!(m.texts("alpha").len(), 1);
}

#[test]
fn an_index_without_words_holds_only_tokens() {
    let mut m = Machine::new();
    m.record(
        &claude("one"),
        &[asks(1, "confidential"), says(1, "a", "indeed")],
    );
    m.update();
    assert!(store::has_words(&m.index()));
    m.words = false;
    m.update();
    assert!(!store::has_words(&m.index()));
    assert_eq!(m.total().requests, 1);
    m.store()
        .db
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    let bytes = fs::read(m.index().join("index.db")).unwrap();
    for word in ["confidential", "indeed"] {
        assert!(memchr::memmem::find(&bytes, word.as_bytes()).is_none());
    }
}

#[test]
fn the_oldest_conversations_give_way_and_come_back_when_they_go_on() {
    let mut m = Machine::new();
    m.limit = 5_000;
    let mut paths = vec![];
    for i in 0..5 {
        let text = format!("alpha{i} {}", "filler ".repeat(250));
        let path = m.record(
            &claude(&format!("r{i}")),
            &[asks(1, &text), says(1, &format!("{i}"), "x")],
        );
        age(&path, 10 * (5 - i));
        paths.push(path);
    }
    m.update();
    assert_eq!((m.search("alpha4").total, m.search("alpha0").total), (1, 0));
    let left_out = m.search("alpha4").left_out;
    assert!((2..5).contains(&left_out), "{left_out}");
    assert_eq!(m.total().requests, 5, "tokens stay");
    assert_eq!(m.update(), Outcome::Done(false));
    append(&paths[0], &format!("{}\n", asks(9, "more")));
    m.update();
    assert_eq!(m.search("alpha0").total, 1);
}

#[test]
fn an_update_that_is_stopped_goes_on_later() {
    let m = Machine::new();
    let lines: Vec<_> = (0..500).map(|i| asks(1, &format!("alpha {i}"))).collect();
    m.record(&claude("one"), &lines);
    let progress = Progress::default();
    progress.stop.store(true, Ordering::Relaxed);
    let stopped = update::update(&m.index(), true, &m.roots, TEXT, &progress).unwrap();
    assert_eq!(stopped, Outcome::Stopped);
    // One line was read, and the rest is not forgotten.
    assert_eq!(m.update(), Outcome::Done(true));
    assert_eq!(m.search("alpha").total, 500);
}

/// Every byte the index left on the disk.
fn left(dir: &Path) -> Vec<u8> {
    let files = fs::read_dir(dir).unwrap().flatten();
    files.flat_map(|f| fs::read(f.path()).unwrap()).collect()
}

fn holds(bytes: &[u8], word: &str) -> bool {
    memchr::memmem::find(bytes, word.as_bytes()).is_some()
}

#[test]
fn words_of_a_deleted_or_rewritten_record_leave_the_disk() {
    let m = Machine::new();
    let gone = m.record(
        &claude("gone"),
        &[asks(1, "xylophone"), asks(1, "zanzibar")],
    );
    let other = m.record(&claude("other"), &[asks(1, "quagmire"), asks(1, "kumquat")]);
    for i in 0..20 {
        m.record(&claude(&format!("r{i}")), &[asks(1, "something else")]);
    }
    m.update();
    let before = left(&m.index());
    assert!(holds(&before, "xylophone") && holds(&before, "kumquat"));
    fs::remove_file(gone).unwrap();
    m.record(&claude("other"), &[asks(2, "replaced")]);
    assert!(other.exists());
    m.update();
    let after = left(&m.index());
    for word in ["xylophone", "zanzibar", "quagmire", "kumquat"] {
        assert!(!holds(&after, word), "{word} is still there");
    }
}

#[test]
fn the_same_words_in_two_conversations_are_two_matches() {
    let m = Machine::new();
    m.record(
        &claude("one"),
        &[asks(1, "First"), asks(1, "Run the tests")],
    );
    m.record(
        &claude("two"),
        &[asks(2, "Second"), asks(2, "Run the tests")],
    );
    m.record(&claude("three"), &[asks(3, "Run the tests")]);
    m.record(&claude("four"), &[asks(4, "Run the tests")]);
    m.update();
    assert_eq!(m.search("tests").total, 4);
}

#[test]
fn impossible_counts_are_left_out() {
    let m = Machine::new();
    let mut wrong = says(1, "a", "one");
    wrong["message"]["usage"] = json!({"input_tokens": 1e300, "cache_read_input_tokens": 1e300,
        "cache_creation_input_tokens": -5, "output_tokens": "many"});
    m.record(&claude("one"), &[wrong, says(1, "b", "two")]);
    m.update();
    let sum = m.total();
    assert_eq!((sum.requests, sum.tokens.output), (1, 50));
}

#[test]
fn a_worktree_that_was_removed_still_belongs_to_its_project() {
    let m = Machine::new();
    let main = m.home.path().join("code/main");
    let linked = m.home.path().join("code/linked");
    fs::create_dir_all(main.join(".git/worktrees/linked")).unwrap();
    fs::create_dir_all(&linked).unwrap();
    let git = format!("gitdir: {}/.git/worktrees/linked\n", main.display());
    fs::write(linked.join(".git"), git).unwrap();
    let mut said = asks(1, "alpha");
    said["cwd"] = linked.to_str().into();
    m.record(&claude("one"), &[said]);
    m.update();
    fs::remove_dir_all(&linked).unwrap();
    let project = Filter {
        project: Some(main.clone()),
        ..Filter::default()
    };
    let found = m.search_by("alpha", &project);
    assert_eq!(found.total, 1);
    assert_eq!(found.conversations[0].project, main.to_str().unwrap());
}

#[test]
fn a_database_that_cannot_be_read_now_is_not_a_deleted_one() {
    let m = Machine::new();
    let path = m.home.path().join("opencode.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        r#"CREATE TABLE session_v2(id TEXT, parent_id TEXT, directory TEXT,
            time_created INT, time_updated INT);
        CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT, seq INT,
            time_created INT, time_updated INT, data TEXT);
        INSERT INTO session_v2 VALUES('ses_1', NULL, '/made/up', 1000, 2000);
        INSERT INTO session_message VALUES('m1', 'ses_1', 'user', 1, 1001, 1001,
            '{"text": "Mow the lawn"}');"#,
    )
    .unwrap();
    drop(db);
    m.update();
    let whole = fs::read(&path).unwrap();
    fs::write(&path, vec![7; 5000]).unwrap();
    m.update();
    let count = |m: &Machine| m.search("").conversations.len();
    assert_eq!(count(&m), 1);
    fs::write(&path, whole).unwrap();
    m.update();
    assert_eq!(m.search("lawn").total, 1);
    fs::remove_file(&path).unwrap();
    m.update();
    assert_eq!(count(&m), 0);
}

#[test]
fn a_pipe_in_place_of_a_file_of_git_does_not_hold_a_search() {
    let m = Machine::new();
    let folder = m.home.path().join("code");
    fs::create_dir_all(&folder).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(folder.join(".git"))
        .status();
    assert!(made.unwrap().success());
    let mut said = asks(1, "alpha");
    said["cwd"] = folder.to_str().into();
    m.record(&claude("one"), &[said]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        m.update();
        let _ = tx.send(m.search("alpha").total);
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(20)), Ok(1));
}
