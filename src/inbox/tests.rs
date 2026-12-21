use super::*;
use crate::{Page, ui};
use crossterm::event::{KeyEvent, KeyModifiers, MouseEvent};
use ratatui::{Terminal, backend::TestBackend};

fn question(root: &std::path::Path, number: i64) -> Item {
    Item {
        task: 1,
        run: 2,
        root: root.into(),
        owner: "tabs".into(),
        goal: "Open tabs".into(),
        kind: Kind::Question {
            id: number,
            body: format!("Question number {number}"),
        },
    }
}

fn screen(app: &mut App, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..h)
        .map(|row| {
            let mut line = String::new();
            let mut col = 0;
            while col < w {
                let symbol = buffer[(col, row)].symbol();
                line.push_str(symbol);
                col += unicode_width::UnicodeWidthStr::width(symbol).max(1) as u16;
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(app: &mut App, key: Key) {
    assert!(
        app.handle(Event::Key(KeyEvent::new(key, KeyModifiers::NONE)))
            .unwrap()
    );
}

fn click(app: &mut App, action: Action) {
    let (column, row) = (0..10)
        .flat_map(|row| (0..44).map(move |x| (x, row)))
        .find(|&(x, y)| app.layout.inbox.hit(x, y) == Some(action))
        .expect("action fits");
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        assert!(
            app.handle(Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE
            }))
            .unwrap()
        );
    }
}

#[test]
fn questions_in_a_collapsed_project_keep_their_identity_and_the_original_tab() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![a.path().into(), b.path().into()]).unwrap();
    app.collapsed.insert(b.path().into());
    app.current_mut().open(Page::Task(77));
    app.current_mut().tabs[0].top = 9;
    let q = |n| question(b.path(), n);
    let query = Query::new(&app).unwrap();
    assert!(query.roots.contains(&b.path().to_owned()));
    assert!(Snapshot(query, Ok(vec![q(1), q(2)])).apply(&mut app));
    assert!(screen(&mut app, 80, 20).contains("Inbox 2"));
    app.focus_session = Some(123);
    press(&mut app, Key::Char('i'));
    assert!(app.focus_session.is_none());
    assert!(screen(&mut app, 44, 10).contains("2 new"));
    click(&mut app, Action::Open(1));
    assert!(screen(&mut app, 44, 10).contains("Question number 2"));
    app.inbox.replace(vec![q(2), q(3)]);
    press(&mut app, Key::Esc);
    assert!(screen(&mut app, 44, 10).contains("1 new"));
    assert_eq!(app.inbox.index, 0);
    assert_eq!(app.inbox.items.len(), 2);
    click(&mut app, Action::Back);
    assert!(!app.inbox.open && !app.attached);
    assert_eq!(app.current().page(), Some(&Page::Task(77)));
    assert_eq!(app.current().tabs[0].top, 9);
    assert!(app.collapsed.contains(b.path()));
}

#[test]
fn superseded_question_keeps_draft_and_never_retargets_input() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    app.inbox.replace(vec![question(dir.path(), 1)]);
    app.inbox.show().unwrap();
    screen(&mut app, 44, 10);
    press(&mut app, Key::Enter);
    screen(&mut app, 44, 10);
    click(&mut app, Action::Reply);
    app.handle(Event::Paste("질문 답변".into())).unwrap();
    app.inbox.replace(vec![question(dir.path(), 2)]);
    let text = screen(&mut app, 44, 10);
    assert!(
        text.contains("No longer pending") && text.contains("질문 답변"),
        "{text}"
    );
    app.handle(Event::Key(KeyEvent::new(
        Key::Char('s'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    screen(&mut app, 44, 10);
    press(&mut app, Key::Enter);
    assert!(app.inbox.saving.is_none());
    assert!(screen(&mut app, 44, 10).contains("질문 답변"));
    assert_eq!(app.inbox.items[0], question(dir.path(), 2));
}

#[test]
fn old_reads_do_not_resurrect_items_after_membership_change_or_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let item = question(dir.path(), 5);
    app.inbox.replace(vec![item.clone()]);
    let old = Query::new(&app).unwrap();
    app.inbox.restrict(&[]);
    assert!(!Snapshot(old, Ok(vec![item.clone()])).apply(&mut app));
    assert!(app.inbox.items.is_empty());
    app.inbox.replace(vec![item.clone()]);
    app.inbox.show().unwrap();
    app.inbox.act(Action::Open(0), &app.trees);
    app.inbox.act(Action::Reply, &app.trees);
    let (tx, rx) = mpsc::channel();
    let old = Query::new(&app).unwrap();
    app.inbox.saving = Some(rx);
    assert!(Query::new(&app).is_none());
    tx.send(Ok(())).unwrap();
    assert!(app.inbox.poll());
    assert!(!Snapshot(old, Ok(vec![item])).apply(&mut app));
    assert!(app.inbox.items.is_empty() && app.inbox.refresh);
}

#[test]
fn compact_review_decisions_are_explicit_and_reads_can_fail() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let mut item = question(dir.path(), 4);
    item.kind = Kind::Review {
        result: "result".into(),
        evidence: "evidence".into(),
    };
    app.inbox.replace(vec![item]);
    app.inbox.show().unwrap();
    screen(&mut app, 44, 10);
    press(&mut app, Key::Enter);
    screen(&mut app, 44, 10);
    click(&mut app, Action::Revise);
    assert!(screen(&mut app, 44, 10).contains("Request changes"));
    press(&mut app, Key::Esc);
    screen(&mut app, 44, 10);
    click(&mut app, Action::Accept);
    press(&mut app, Key::Esc);
    let query = Query::new(&app).unwrap();
    assert!(Snapshot(query, Err("Read failed".into())).apply(&mut app));
    assert!(screen(&mut app, 44, 10).contains("Read failed"));
    press(&mut app, Key::Char('a'));
    assert!(app.inbox.detail.as_ref().unwrap().draft.is_none());
    screen(&mut app, 15, 4);
    press(&mut app, Key::Esc);
    assert!(app.inbox.open);
}

#[test]
fn composing_allows_scrolling_the_request_and_survives_a_tiny_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let mut item = question(dir.path(), 1);
    item.kind = Kind::Question {
        id: 1,
        body: "First\nSecond\nThird\nFourth\nFifth\nLast".into(),
    };
    app.inbox.replace(vec![item]);
    app.inbox.show().unwrap();
    screen(&mut app, 44, 10);
    press(&mut app, Key::Enter);
    screen(&mut app, 44, 10);
    press(&mut app, Key::Char('r'));
    let repeat = KeyEvent::new_with_kind(Key::Char('r'), KeyModifiers::NONE, KeyEventKind::Repeat);
    app.handle(Event::Key(repeat)).unwrap();
    app.handle(Event::Paste("draft".into())).unwrap();
    let text = screen(&mut app, 44, 10);
    assert!(text.contains("draft") && !text.contains("rdraft"));
    press(&mut app, Key::PageDown);
    press(&mut app, Key::PageDown);
    assert!(screen(&mut app, 44, 10).contains("Last"));
    screen(&mut app, 36, 8);
    press(&mut app, Key::Esc);
    assert!(screen(&mut app, 44, 10).contains("draft"));
}

#[test]
fn delivery_is_visible_after_read_without_a_permanent_badge() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let mut item = question(dir.path(), 1);
    item.kind = Kind::Undelivered {
        id: 1,
        body: "Which tab?".into(),
        answer: "Last".into(),
        delivered: false,
    };
    app.inbox.replace(vec![item]);
    assert_eq!(app.inbox.label(), "i Inbox 1");
    app.inbox.show().unwrap();
    screen(&mut app, 44, 10);
    press(&mut app, Key::Enter);
    assert!(screen(&mut app, 80, 20).contains("Check the old process"));
    press(&mut app, Key::Esc);
    assert!(screen(&mut app, 44, 10).contains("Undelivered"));
    assert_eq!(app.inbox.label(), "i Inbox");
}

#[test]
fn narrow_footer_keeps_terminal_and_inbox_reachable() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    app.current_mut().open(Page::Terminal(42));
    app.inbox.replace(vec![question(dir.path(), 1)]);
    screen(&mut app, 44, 10);
    for action in [crate::Action::Inbox, crate::Action::Connect] {
        assert!((0..44).any(|x| app.layout.hit((x, 9).into()) == Some(action)));
    }
}
