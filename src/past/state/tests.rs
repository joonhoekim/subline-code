use super::{
    super::{
        query::{Conversation, Hit},
        scan::{Tokens, Who},
    },
    *,
};
use crate::{
    Action,
    app::{PastAction, ReadAction},
    testing::*,
    transcript::job::RecordJob,
};
use crossterm::event::{Event, KeyCode as Key, KeyEvent, KeyModifiers};
use serde_json::json;

/// Three questions, the second far enough above the others to be out of sight.
fn record(dir: &std::path::Path) -> (PathBuf, u64) {
    let path = dir.join("projects/x/0b1c2d3e-0000-4000-8000-000000000001.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (mut text, mut at) = (String::new(), 0);
    for i in 0..60 {
        if i == 5 {
            at = text.len() as u64;
        }
        let said = if i == 5 {
            "Where is the needle?"
        } else {
            "Something else"
        };
        let line = json!({"type": "user", "message": {"role": "user", "content": said}});
        text += &format!("{line}\n");
    }
    std::fs::write(&path, text).unwrap();
    (path, at)
}

fn found(path: PathBuf, at: u64) -> Found {
    let conversation = |n: u64| Conversation {
        path: path.clone(),
        kind: Kind::Claude,
        id: Some("0b1c2d3e-0000-4000-8000-000000000001".into()),
        folder: Some("/made/up".into()),
        project: "/made/up".into(),
        title: Some(format!("Title {n}")),
        updated: 1_790_000_000_000,
        helper: false,
    };
    let hit = |before: &str, at| Hit {
        conversation: 0,
        at,
        time: 1_790_000_000_000,
        who: Who::User,
        before: before.into(),
        matched: "needle".into(),
        after: "?".into(),
    };
    Found {
        conversations: vec![conversation(1)],
        hits: vec![hit("Another ", 0), hit("Where is the ", at)],
        total: 2,
        left_out: 3,
    }
}

fn answer(app: &mut App, found: Found) {
    let question = wanted(app);
    SearchJob::apply((question, 1, Ok(found)), app);
}

fn window() -> (tempfile::TempDir, App, u64) {
    let dir = tempfile::tempdir().unwrap();
    let (path, at) = record(dir.path());
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    app.act(Action::Past(PastAction::Search)).unwrap();
    "needle".chars().for_each(|c| key(&mut app, Key::Char(c)));
    answer(&mut app, found(path, at));
    (dir, app, at)
}

#[test]
fn a_match_opens_the_conversation_at_its_words() {
    let (_dir, mut app, _) = window();
    let text = screen(&mut app, 100, 24).join("\n");
    assert!(text.contains("Where is the needle?"), "{text}");
    assert!(text.contains("2 messages · 3 older not searched"), "{text}");
    key(&mut app, Key::Down);
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    for _ in 0..5 {
        draw(&mut app, 100, 24);
        let job = RecordJob::visible(&app).unwrap();
        RecordJob::apply(job.read(), &mut app);
    }
    let text = screen(&mut app, 100, 24).join("\n");
    assert!(text.contains("Where is the needle?"), "{text}");
    // Going back shows the same list.
    app.act(Action::Past(PastAction::Search)).unwrap();
    assert_eq!(app.past.count(), 2);
}

#[test]
fn a_click_opens_a_match_and_letters_belong_to_the_field() {
    let (_dir, mut app, _) = window();
    // These are commands of the window elsewhere.
    "qn,".chars().for_each(|c| key(&mut app, Key::Char(c)));
    assert_eq!(&*app.past.query, "needleqn,");
    assert!(!app.past.answers());
    draw(&mut app, 100, 24);
    click(&mut app, Action::Past(PastAction::Row(1)));
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    assert!(
        !app.layout
            .targets
            .iter()
            .any(|(_, a)| *a == Action::Read(ReadAction::Open))
    );
}

#[test]
fn new_matches_do_not_move_the_selection() {
    let (_dir, mut app, at) = window();
    app.past.in_list = true;
    app.past.index = 1;
    let mut more = found(app.current().tree.root.join("other"), 0);
    let first = found(more.conversations[0].path.clone(), at);
    answer(&mut app, first.clone());
    app.past.index = 1;
    more.hits.insert(
        0,
        Hit {
            at: 7,
            ..more.hits[0].clone()
        },
    );
    more.hits[2].at = at;
    answer(&mut app, more);
    assert_eq!(app.past.index, 2);
}

#[test]
fn a_small_window_keeps_the_field_and_a_match() {
    let (_dir, mut app, _) = window();
    app.wide = true;
    let text = screen(&mut app, 44, 10).join("\n");
    assert!(
        text.contains("⌕ needle") && text.contains("Claude Code"),
        "{text}"
    );
    // Words before a match give way to it.
    let mut found = found("/x".into(), 0);
    found.hits[0].before = "한국어 words that fill the whole row ".into();
    answer(&mut app, found);
    let text = screen(&mut app, 44, 10).join("\n");
    assert!(text.contains("row needle"), "{text}");
}

#[test]
fn searching_that_is_off_says_so_and_reads_nothing() {
    let (_dir, mut app, _) = window();
    app.preferences.choose(&WORDS, 0);
    let text = screen(&mut app, 100, 24).join("\n");
    assert!(text.contains("Searching conversations is off"), "{text}");
    assert!(SearchJob::visible(&app).is_none());
    // Once more, to delete what there is.
    let job = UpdateJob::visible(&app).unwrap();
    assert!(!job.needed && !job.words);
    UpdateJob::apply((false, Ok(Outcome::Done(false))), &mut app);
    assert!(UpdateJob::visible(&app).is_none());
    assert_eq!(app.past.count(), 0);
}

#[test]
fn an_update_ends_when_nobody_looks() {
    let (_dir, mut app, _) = window();
    draw(&mut app, 100, 24);
    assert!(UpdateJob::visible(&app).is_some());
    app.poll_past();
    assert!(!app.past.progress.stop.load(Ordering::Relaxed));
    app.act(Action::View(crate::app::ViewAction::Home)).unwrap();
    draw(&mut app, 100, 24);
    app.poll_past();
    assert!(app.past.progress.stop.load(Ordering::Relaxed));
    assert!(UpdateJob::visible(&app).is_none());
}

#[test]
fn tokens_are_listed_by_day_project_agent_and_model() {
    let (_dir, mut app, _) = window();
    app.act(Action::Past(PastAction::Tokens)).unwrap();
    let group = |day: &str, model: &str| Group {
        day: day.into(),
        project: "/made/up".into(),
        agent: "claude".into(),
        model: model.into(),
    };
    let sum = |cost: f64, unpriced| Sum {
        requests: 2,
        tokens: Tokens {
            input: 1_234_567,
            output: 999,
            ..Tokens::default()
        },
        cost,
        unpriced,
    };
    let groups = BTreeMap::from([
        (group("2026-12-01", "one"), sum(1.5, 0)),
        (group("2026-12-02", "two"), sum(0.0, 2)),
    ]);
    let question = app.past.narrow.question(&app);
    let counted = Counted {
        groups,
        prices: "List prices of 2026-12-22".into(),
    };
    TokensJob::apply((question, 1, Ok(counted)), &mut app);
    app.past.complete = true;
    let row = |app: &mut App, name: &str| {
        let all = screen(app, 160, 24);
        all.into_iter()
            .find(|l| l.contains(name))
            .unwrap_or_default()
    };
    assert!(row(&mut app, "2026-12-01").contains("$1.50"));
    assert!(row(&mut app, "2026-12-02").contains("–"));
    let total = row(&mut app, "Total");
    assert!(
        total.contains("2.5M") && total.contains("$1.50+"),
        "{total}"
    );
    assert!(row(&mut app, "List prices").contains("no price for two"));
    for _ in 0..3 {
        key(&mut app, Key::Right);
    }
    assert_eq!(app.past.by, By::Model);
    assert!(row(&mut app, "one").contains("$1.50"));
    app.wide = true;
    let small = screen(&mut app, 44, 10).join("\n");
    assert!(small.contains("$1.50+") && small.contains("one"), "{small}");
    let alt = KeyEvent::new(Key::Char('t'), KeyModifiers::ALT);
    app.handle(Event::Key(alt)).unwrap();
    assert_eq!(app.past.narrow.span, Span::Today);
    assert!(TokensJob::urgent(&app));
}

#[test]
fn days_start_at_midnight() {
    assert!(days_ago(1) > days_ago(2) && days_ago(1) <= days_ago(-5));
    assert!(days_ago(1) - days_ago(8) >= 6 * 86_400_000);
    for (n, text) in [
        (999, "999"),
        (1000, "1.0k"),
        (9_960, "10k"),
        (999_700, "1.0M"),
    ] {
        assert_eq!(crate::pages::short(n), text);
    }
}

#[test]
fn a_page_reads_no_records_until_the_user_does_something_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    for (page, action) in [
        (Page::Past, PastAction::Field),
        (Page::Tokens, PastAction::Tokens),
    ] {
        // As after a start that opened the tabs of the last time.
        app.past = Past::default();
        app.current_mut().open(page);
        let text = screen(&mut app, 100, 24).join("\n");
        assert!(text.contains(crate::pages::RESTS), "{text}");
        assert!(UpdateJob::visible(&app).is_none());
        click(&mut app, Action::Past(action));
        draw(&mut app, 100, 24);
        assert!(UpdateJob::visible(&app).is_some());
        // Deleted by a command: it is not made again behind the user's back.
        UpdateJob::apply((true, Ok(Outcome::Done(true))), &mut app);
        assert!(UpdateJob::visible(&app).unwrap().built);
        UpdateJob::apply((true, Ok(Outcome::Deleted)), &mut app);
        assert!(UpdateJob::visible(&app).is_none() && app.past.found.is_none());
        key(&mut app, Key::Down);
        assert!(UpdateJob::visible(&app).is_some_and(|job| !job.built));
    }
}
