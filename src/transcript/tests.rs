use super::{
    Decoded, Event as Said, Kind,
    entries::{Body, build, turn},
    job::RecordJob,
    reader::{Line, Record, STEP},
};
use crate::{app::ReadAction, background::Job, testing::*};
use serde_json::{Value, json};
use std::{fs::File, io::Write, path::PathBuf};

mod turns;

const ID1: &str = "0b1c2d3e-0000-4000-8000-000000000001";

fn asks(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": text}})
}

fn says(id: &str, text: &str) -> Value {
    json!({"type": "assistant", "message": {"id": id, "model": "model-x",
        "content": [{"type": "text", "text": text}],
        "usage": {"input_tokens": 10, "cache_read_input_tokens": 1990, "output_tokens": 7}}})
}

fn events(kind: Kind, record: Value) -> Vec<Said> {
    match kind.format().decode(&record) {
        Decoded::Events(events) => events,
        _ => vec![],
    }
}

fn lines(kind: Kind, records: &[Value]) -> Vec<Line> {
    let number = records.iter().enumerate();
    number
        .map(|(i, r)| Line {
            at: i as u64 * 10,
            events: Some(events(kind, r.clone())),
        })
        .collect()
}

fn bodies(kind: Kind, records: &[Value]) -> Vec<Body> {
    let all = build(&lines(kind, records));
    all.into_iter().map(|e| e.body).collect()
}

#[test]
fn a_tool_call_gets_its_result_and_its_edit() {
    let call = json!({"type": "assistant", "message": {"id": "a", "content": [
        {"type": "thinking", "thinking": "hm"},
        {"type": "tool_use", "id": "t1", "name": "Edit", "input": {"file_path": "/x/a.rs"}}]}});
    let result = json!({"type": "user",
        "toolUseResult": {"structuredPatch": [{"oldStart": 1, "oldLines": 1, "newStart": 1,
            "newLines": 1, "lines": ["-old", "+new"]}]},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "t1",
            "content": [{"type": "text", "text": "done"}]}]}});
    let all = bodies(Kind::Claude, &[asks("fix"), call, result.clone()]);
    assert_eq!(all[0], Body::User("fix".into()));
    assert_eq!(all[1], Body::Thinking("hm".into()));
    let Body::Tool {
        name,
        summary,
        result: text,
        diff,
        failed,
        ..
    } = &all[2]
    else {
        panic!("{all:?}");
    };
    assert_eq!(
        (name.as_str(), summary.as_str(), *failed),
        ("Edit", "/x/a.rs", false)
    );
    assert_eq!(text.as_deref(), Some("done"));
    let patch = "diff --git a/file b/file\n@@ -1,1 +1,1 @@\n-old\n+new\n";
    assert_eq!(&**diff, patch);
    assert!(matches!(&all[3], Body::Changed(files) if files.len() == 1));
    assert_eq!(all.len(), 4);
    // Its call can be in a part that is not loaded.
    let alone = bodies(Kind::Claude, &[result]);
    assert!(matches!(&alone[0], Body::Tool { name, .. } if name == "Result"));
}

#[test]
fn wrappers_and_bookkeeping_are_not_the_users_words() {
    let said = |text| events(Kind::Claude, asks(text));
    let command = "<command-name>/review</command-name>\n<command-args>src</command-args>";
    assert_eq!(said(command), [Said::User("/review src".into())]);
    assert_eq!(said("<system-reminder>x</system-reminder>"), []);
    assert_eq!(
        said("[Request interrupted by user]"),
        [Said::Note("Interrupted".into())]
    );
    let mut meta = asks("hidden");
    meta["isMeta"] = true.into();
    assert_eq!(events(Kind::Claude, meta), []);
    let queued = |origin: Value| {
        let record = json!({"type": "attachment", "attachment": {"type": "queued_command",
            "commandMode": "prompt", "prompt": "also this", "origin": origin}});
        events(Kind::Claude, record)
    };
    assert_eq!(
        queued(json!({"kind": "human"})),
        [Said::User("also this".into())]
    );
    assert_eq!(queued(json!({"kind": "task"})), []);
    let unknown = Kind::Claude
        .format()
        .decode(&json!({"type": "from-the-future"}));
    assert!(matches!(unknown, Decoded::Unknown));
}

#[test]
fn one_answer_in_several_records_counts_its_tokens_once() {
    let all = bodies(
        Kind::Claude,
        &[asks("a"), says("m", "one"), says("m", "two"), asks("b")],
    );
    let total = Body::Total {
        model: Some("model-x".into()),
        read: 2000,
        wrote: 7,
    };
    assert_eq!(all[3], total);
    assert_eq!(all[4], Body::User("b".into()));
}

fn item(payload: Value) -> Value {
    json!({"type": "response_item", "payload": payload})
}

#[test]
fn a_codex_record_reads_the_same_way() {
    let message = |role: &str, text: &str| {
        item(
            json!({"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]}),
        )
    };
    let done = json!({"type": "event_msg", "payload": {"type": "item_completed",
        "item": {"type": "AgentMessage", "content": [{"type": "Text", "text": "done"}]}}});
    let records = [
        json!({"type": "turn_context", "payload": {"model": "model-y"}}),
        message("developer", "rules"),
        message("user", "<environment_context>x</environment_context>"),
        message("user", "list them"),
        item(
            json!({"type": "function_call", "call_id": "c", "name": "exec_command",
            "arguments": "{\"cmd\":\"ls -a\"}"}),
        ),
        item(json!({"type": "function_call_output", "call_id": "c", "output": "a\nb"})),
        item(
            json!({"type": "custom_tool_call", "call_id": "p", "name": "apply_patch",
            "input": "*** Begin Patch\n*** Update File: a.rs\n-x\n+y\n*** End Patch"}),
        ),
        message("assistant", "done"),
        done,
        json!({"type": "event_msg", "payload": {"type": "token_count",
            "info": {"last_token_usage": {"input_tokens": 5, "output_tokens": 6}}}}),
    ];
    let all = bodies(Kind::Codex, &records);
    assert_eq!(all[0], Body::User("list them".into()));
    let Body::Tool {
        summary, result, ..
    } = &all[1]
    else {
        panic!("{all:?}")
    };
    assert_eq!(
        (summary.as_str(), result.as_deref()),
        ("ls -a", Some("a\nb"))
    );
    assert!(matches!(&all[2], Body::Tool { summary, diff, .. }
        if summary == "a.rs" && diff.contains("+y")));
    assert_eq!(all[3], Body::Answer("done".into()));
    assert!(matches!(&all[4], Body::Total { model: Some(m), read: 5, wrote: 6 } if m == "model-y"));
    assert_eq!(all.len(), 5);
}

fn record_file(dir: &Path, records: &[Value]) -> PathBuf {
    let folder = dir.join("projects/-w");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{ID1}.jsonl"));
    let text: String = records.iter().map(|r| format!("{r}\n")).collect();
    fs::write(&path, text).unwrap();
    path
}

/// Longer than a few reading steps.
fn long() -> Vec<Value> {
    let filler: String = (0..600).map(|n| format!("w{n} ")).collect();
    (0..900)
        .map(|i| {
            if i % 100 == 0 {
                asks(&format!("question {i}"))
            } else {
                says(&format!("m{i}"), &format!("answer {i} {filler}"))
            }
        })
        .collect()
}

#[test]
fn a_part_is_whole_lines_and_the_unfinished_one_waits() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &long());
    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(b"{\"type\":\"user\",\"mess").unwrap();
    let format = Kind::Claude.format();
    let mut record = Record::open(&path).unwrap();
    let end = record.complete().unwrap();
    assert!(end < record.len && record.len > 4 * STEP);
    let mut all = vec![];
    let mut at = end;
    while at > 0 {
        let (start, lines) = record.older(at, format).unwrap();
        assert!(start < at);
        all.splice(0..0, lines);
        at = start;
    }
    assert_eq!(all.len(), 900);
    assert!(all.iter().all(|l| l.events.is_some()));
    let mut forward = vec![];
    while at < end {
        let (next, lines) = record.newer(at, format).unwrap();
        assert!(next > at);
        forward.extend(lines);
        at = next;
    }
    assert_eq!(forward, all);
    assert_eq!(record.newer(end, format).unwrap(), (end, vec![]));
}

#[test]
fn a_line_longer_than_a_step_is_read_and_damage_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let big = "x".repeat(3 * STEP as usize);
    let path = record_file(dir.path(), &[asks("first"), asks(&big), asks("last")]);
    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(b"not json\n\n").unwrap();
    let format = Kind::Claude.format();
    let mut record = Record::open(&path).unwrap();
    let (start, tail) = record.older(record.len, format).unwrap();
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[1].events, None);
    let (start, middle) = record.older(start, format).unwrap();
    assert_eq!(middle.len(), 1);
    assert_eq!(record.older(start, format).unwrap().0, 0);
    let (end, first) = record.newer(0, format).unwrap();
    assert_eq!(first.len(), 1);
    let (end, rest) = record.newer(end, format).unwrap();
    assert_eq!((end, rest.len()), (record.len, 3));
}

/// Answer the view's requests until it has none.
fn settle(app: &mut App) {
    for _ in 0..200 {
        draw(app, 100, 24);
        let job = RecordJob::visible(app).unwrap();
        let changed = RecordJob::apply(job.read(), app);
        if !changed && !RecordJob::urgent(app) {
            draw(app, 100, 24);
            return;
        }
    }
    panic!("The view never settles");
}

fn opened(path: &Path) -> App {
    let mut app = App::new(vec![path.parent().unwrap().into()]).unwrap();
    app.current_mut()
        .open(Page::Conversation(workspace::Record {
            session: "earlier".into(),
            transcript: Some(path.to_str().unwrap().into()),
            resume: None,
            cwd: None,
            at: 0,
        }));
    settle(&mut app);
    app
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
    let row = |y| {
        (0..width)
            .map(|x| frame.buffer[(x, y)].symbol())
            .collect::<String>()
    };
    (0..height).map(|y| row(y) + "\n").collect()
}

fn shows(app: &mut App, text: &str) -> bool {
    screen(app, 100, 24).contains(text)
}

fn append(path: &Path, record: &Value) {
    let mut file = File::options().append(true).open(path).unwrap();
    writeln!(file, "{record}").unwrap();
}

#[test]
fn the_view_starts_at_the_end_and_follows_only_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &long());
    let mut app = opened(&path);
    assert!(shows(&mut app, "model-x"));
    append(&path, &asks("a new question"));
    settle(&mut app);
    assert!(shows(&mut app, "a new question"));
    key(&mut app, Key::PageUp);
    settle(&mut app);
    let text = |app: &mut App| {
        let all = screen(app, 100, 24);
        all.lines().take(21).map(str::to_owned).collect::<Vec<_>>()
    };
    let before = text(&mut app);
    append(&path, &asks("unseen question"));
    settle(&mut app);
    assert!(!shows(&mut app, "unseen question"));
    assert!(shows(&mut app, "↓ Latest"));
    assert_eq!(before, text(&mut app));
    click(&mut app, Action::Read(ReadAction::Latest(0)));
    settle(&mut app);
    assert!(shows(&mut app, "unseen question"));
}

#[test]
fn messages_and_text_are_found_in_parts_that_are_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let mut records = long();
    records[5] = says("needle", "The Needle is here");
    let path = record_file(dir.path(), &records);
    let mut app = opened(&path);
    for n in [800, 700] {
        key(&mut app, Key::Char('{'));
        settle(&mut app);
        assert!(shows(&mut app, &format!("question {n}")), "{n}");
    }
    key(&mut app, Key::Char('}'));
    settle(&mut app);
    assert!(shows(&mut app, "question 800"));
    let find = KeyEvent::new(Key::Char('f'), KeyModifiers::CONTROL);
    app.handle(Event::Key(find)).unwrap();
    app.handle(Event::Paste("needle".into())).unwrap();
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert!(shows(&mut app, "The Needle is here"));
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert!(shows(&mut app, "Nothing more that way"));
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open());
    // The start of the file is near, and the text stays where it is.
    key(&mut app, Key::Char('{'));
    settle(&mut app);
    assert!(shows(&mut app, "question 0"));
}

#[test]
fn a_replaced_file_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &[asks("before"), says("a", "yes")]);
    let mut app = opened(&path);
    assert!(shows(&mut app, "before"));
    fs::remove_file(&path).unwrap();
    settle(&mut app);
    assert!(shows(&mut app, "Cannot read the record"));
    record_file(dir.path(), &[asks("other")]);
    settle(&mut app);
    assert!(shows(&mut app, "other") && !shows(&mut app, "Cannot read"));
}

#[test]
fn a_click_unfolds_a_tool_call_and_the_first_row_stays() {
    let dir = tempfile::tempdir().unwrap();
    let call = json!({"type": "assistant", "message": {"id": "a", "content": [
        {"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "make all"}}]}});
    let result = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t", "content": "\u{1b}[31mbroken", "is_error": true}]}});
    let path = record_file(dir.path(), &[asks("build"), call, result]);
    let mut app = opened(&path);
    assert!(shows(&mut app, "make all") && shows(&mut app, "failed"));
    assert!(!shows(&mut app, "broken"));
    let place = rendered_point(&mut app, "make all", 100, 24);
    pointer_event(&mut app, place, MouseEventKind::Down(MouseButton::Left));
    assert!(shows(&mut app, "[31mbroken"));
    let entries = build(&lines(
        Kind::Claude,
        &[asks("q"), says("a", "x"), says("b", "y"), asks("r")],
    ));
    assert_eq!(turn(&entries, 1).unwrap(), "q\n\nx\n\ny");
}

#[test]
fn a_small_window_shows_the_text_and_the_search() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &[asks("한국어 질문"), says("a", "an answer")]);
    let mut app = opened(&path);
    let all = screen(&mut app, 44, 10);
    assert!(all.contains("an answer"), "{all}");
    app.act(Action::Read(ReadAction::Search)).unwrap();
    screen(&mut app, 44, 10);
    for action in [Action::Read(ReadAction::Find(true)), Action::Cancel] {
        assert!(visible(&app, app.layout.screen, action));
    }
}

/// A finished item that repeats a message of the user is not listed. Going
/// back finds that line first, and has to go on to the message.
#[test]
fn going_back_reaches_a_message_that_the_record_has_twice() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("sessions");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("rollout-2026-01-02T03-04-05-{ID1}.jsonl"));
    let said = |role: &str, text: &str| {
        item(
            json!({"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]}),
        )
    };
    let again = |text: &str| {
        json!({"type": "event_msg", "payload": {"type": "item_completed",
            "item": {"type": "UserMessage", "content": [{"type": "text", "text": text}]}}})
    };
    let filler = "word ".repeat(600);
    let mut records = vec![];
    for i in 0..3 {
        let question = format!("question {i}");
        records.extend([said("user", &question), again(&question)]);
        records.extend((0..400).map(|n| said("assistant", &format!("answer {n} {filler}"))));
    }
    let text: String = records.iter().map(|r| format!("{r}\n")).collect();
    fs::write(&path, text).unwrap();
    let mut app = opened(&path);
    for i in [2, 1, 0] {
        key(&mut app, Key::Char('{'));
        settle(&mut app);
        assert!(shows(&mut app, &format!("question {i}")), "{i}");
    }
    key(&mut app, Key::Char('}'));
    settle(&mut app);
    assert!(shows(&mut app, "question 1"));
}

#[test]
fn a_long_record_of_unknown_kinds_comes_to_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &[]);
    let line = json!({"type": "from-the-future", "x": "x".repeat(4000)});
    fs::write(&path, format!("{line}\n").repeat(5000)).unwrap();
    let mut app = opened(&path);
    assert!(shows(&mut app, "of a kind slc does not know"));
}

#[test]
fn the_lines_after_one_that_is_too_long_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &[asks("first")]);
    let mut file = File::options().append(true).open(&path).unwrap();
    for _ in 0..80 {
        file.write_all(&vec![b'x'; 1 << 20]).unwrap();
    }
    file.write_all(b"\n").unwrap();
    append(&path, &asks("last"));
    let format = Kind::Claude.format();
    let mut record = Record::open(&path).unwrap();
    let mut at = 0;
    let mut all = vec![];
    while at < record.len {
        let (end, lines) = record.newer(at, format).unwrap();
        assert!(end > at);
        all.extend(lines);
        at = end;
    }
    let known: Vec<_> = all.iter().map(|l| l.events.is_some()).collect();
    assert_eq!(known, [true, false, true]);
}

#[test]
fn a_line_with_very_many_results_is_listed() {
    let blocks: Vec<_> = (0..40_000)
        .map(|_| json!({"type": "tool_result", "tool_use_id": "t", "content": "x"}))
        .collect();
    let record = json!({"type": "user", "message": {"content": blocks}});
    let all = build(&lines(Kind::Claude, &[record]));
    assert!(all.windows(2).all(|w| w[0].key < w[1].key));
}
