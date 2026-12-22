use crate::{
    app::ReviewAction,
    changes::load::{Scope, Set},
    diff::{Reach, Spot},
    notes::{Side, form, list, list::Choice},
    sync::read_git,
    testing::*,
};
use std::path::PathBuf;

/// A repository with two changed files and one new one.
fn window() -> (tempfile::TempDir, App) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    git(&base, &["init", "-q", "-b", "main", "repo"]);
    fs::write(root.join("a.rs"), "one\ntwo\nthree\n").unwrap();
    fs::write(root.join("b.rs"), "beta\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    fs::write(root.join("a.rs"), "one\nTWO\nthree\n").unwrap();
    fs::write(root.join("b.rs"), "BETA\n").unwrap();
    fs::write(root.join("c.rs"), "new\n").unwrap();
    let mut app = App::new(vec![root]).unwrap();
    app.notes.folder = Some(base.join("state"));
    draw(&mut app, 120, 24);
    (temp, app)
}

fn scope(set: Set) -> Scope {
    Scope {
        dir: PathBuf::new(),
        set,
    }
}

fn open(app: &mut App, set: Set) {
    app.open_review(scope(set)).unwrap();
    draw(app, 120, 24);
    assert!(read_git(app));
    draw(app, 120, 24);
}

fn act(app: &mut App, action: ReviewAction) {
    app.act(Action::Review(action)).unwrap();
    settle(app);
}

/// Wait for what the action asked other threads for.
fn settle(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(60);
    while app.notes.saving() || app.overlay.is::<form::Form>() && app.tick() {
        app.tick();
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    draw(app, 120, 24);
}

fn press(app: &mut App, code: Key) {
    key(app, code);
    settle(app);
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, Key::Char(c));
    }
}

/// Save the form that is open.
fn save(app: &mut App) {
    let notes = app.book().notes.len();
    key(app, Key::Enter);
    let end = Instant::now() + Duration::from_secs(60);
    while app.overlay.is::<form::Form>() {
        app.tick();
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    settle(app);
    assert!(app.book().notes.len() >= notes);
}

#[test]
fn a_review_opens_from_the_panel_and_the_keyboard_reads_it() {
    let (_temp, mut app) = window();
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    read_git(&mut app);
    draw(&mut app, 120, 24);
    // The keys of the panel still belong to it.
    act(&mut app, ReviewAction::Section(0));
    assert_eq!(
        app.current().page(),
        Some(&Page::Review(scope(Set::Changes)))
    );
    read_git(&mut app);
    draw(&mut app, 120, 24);
    let view = |app: &App| app.view(0).unwrap().file();
    assert!(app.reading());
    assert_eq!(app.view(0).unwrap().document().unwrap().files().len(), 3);
    press(&mut app, Key::Char('}'));
    assert_eq!(view(&app), Some(1));
    press(&mut app, Key::Char('}'));
    press(&mut app, Key::Up);
    assert_eq!(view(&app), Some(1));
    press(&mut app, Key::Esc);
    assert!(!app.reading() && app.current().active.is_some());
    press(&mut app, Key::Enter);
    assert!(app.reading());
    // Tab goes to the panel, where the arrows choose files again.
    press(&mut app, Key::Tab);
    assert!(!app.reading());
    let row = app.current().change;
    press(&mut app, Key::Down);
    assert_eq!(app.current().change, row + 1);
    press(&mut app, Key::Enter);
    assert!(matches!(app.current().page(), Some(Page::Diff(_))));
}

#[test]
fn a_viewed_file_folds_until_its_changes_differ() {
    let (_temp, mut app) = window();
    open(&mut app, Set::Changes);
    let folded = |app: &App, name: &str| app.view(0).unwrap().folded(Path::new(name));
    press(&mut app, Key::Char('m'));
    assert!(folded(&app, "a.rs") && !folded(&app, "b.rs"));
    let root = app.current().tree.root.clone();
    fs::write(root.join("b.rs"), "BETA 2\n").unwrap();
    read_git(&mut app);
    assert!(folded(&app, "a.rs"), "another file changed");
    fs::write(root.join("a.rs"), "one\nZWEI\nthree\n").unwrap();
    read_git(&mut app);
    assert!(!folded(&app, "a.rs"));
    click(&mut app, Action::Review(ReviewAction::Viewed(0, 2)));
    settle(&mut app);
    assert!(folded(&app, "c.rs"));
}

#[test]
fn a_note_is_written_in_the_diff_changed_from_the_list_and_deleted_after_a_question() {
    let (_temp, mut app) = window();
    open(&mut app, Set::Changes);
    press(&mut app, Key::Char('>'));
    press(&mut app, Key::Char('C'));
    assert!(app.overlay.is::<form::Form>());
    // An empty note is not saved and the form stays.
    key(&mut app, Key::Enter);
    settle(&mut app);
    type_text(&mut app, "Why N?");
    // Escape does not throw text away at once.
    key(&mut app, Key::Esc);
    assert!(app.overlay.is::<form::Form>());
    save(&mut app);
    let note = app.book().notes[0].clone();
    assert_eq!((note.side, note.line), (Side::Old, 2));
    assert_eq!(
        (&*note.text, &note.code),
        ("Why N?", &vec!["two".to_owned()])
    );
    press(&mut app, Key::Char('N'));
    assert!(app.overlay.is::<list::Dialog>());
    key(&mut app, Key::Char('e'));
    draw(&mut app, 44, 10);
    type_text(&mut app, "!");
    save(&mut app);
    assert_eq!(app.book().notes[0].text, "Why N?!");
    act(&mut app, ReviewAction::AllNotes);
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('r'));
    settle(&mut app);
    assert!(app.book().notes[0].resolved);
    key(&mut app, Key::Char('d'));
    settle(&mut app);
    assert_eq!(app.book().notes.len(), 1, "nothing chosen or not confirmed");
    if app.overlay.is::<list::Dialog>() {
        key(&mut app, Key::Char('a'));
        key(&mut app, Key::Char('d'));
    }
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert!(app.book().notes.is_empty());
}

#[test]
fn a_drag_selects_lines_and_a_file_takes_a_note_on_any_range() {
    let (_temp, mut app) = window();
    let root = app.current().tree.root.clone();
    open(&mut app, Set::Untracked);
    fs::write(root.join("c.rs"), "1\n2\n3\n4\n").unwrap();
    assert!(read_git(&mut app));
    draw(&mut app, 120, 24);
    let at = |app: &App, row: usize| {
        let mut targets = app.layout.targets.iter();
        let hit =
            |a: &Action| matches!(a, Action::Review(ReviewAction::Point(0, r, _)) if *r == row);
        targets.find(|(_, a)| hit(a)).unwrap().0
    };
    let mouse = |app: &mut App, kind, row| {
        let area = at(app, row);
        app.handle(Event::Mouse(MouseEvent {
            kind,
            column: area.x + 2,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        }))
        .unwrap();
        draw(app, 120, 24);
    };
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 3);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 5);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 5);
    assert_eq!(app.view(0).unwrap().place().unwrap().code, ["2", "3", "4"]);
    // The menu of a row keeps a selection that covers it.
    mouse(&mut app, MouseEventKind::Down(MouseButton::Right), 4);
    assert!(app.overlay.is_open());
    key(&mut app, Key::Esc);
    assert_eq!(app.view(0).unwrap().place().unwrap().code.len(), 3);

    app.open_page(Page::File(root.join("a.rs")));
    app.load().unwrap();
    draw(&mut app, 120, 24);
    key(&mut app, Key::Char('C'));
    key(&mut app, Key::Tab);
    key(&mut app, Key::Backspace);
    type_text(&mut app, "2-3");
    key(&mut app, Key::Tab);
    type_text(&mut app, "both");
    let end = Instant::now() + Duration::from_secs(60);
    while !app.tick() {
        assert!(Instant::now() < end, "the file is read");
        std::thread::yield_now();
    }
    save(&mut app);
    let note = &app.book().notes[0];
    assert_eq!(
        (note.line, &note.code[..]),
        (2, &["TWO".into(), "three".into()][..])
    );
}

#[test]
fn the_exact_text_shows_before_it_is_sent_and_the_likely_session_comes_first() {
    let (_temp, mut app) = window();
    open(&mut app, Set::Changes);
    press(&mut app, Key::Char('>'));
    press(&mut app, Key::Char('C'));
    type_text(&mut app, "Explain this");
    save(&mut app);
    let root = app.current().tree.root.clone();
    let session = |id, name: &str, agent: Option<&str>| Session {
        name: name.into(),
        agent_program: agent.map(Into::into),
        ..session_row(id, None, &root)
    };
    app.offline = false;
    app.current_mut().sessions = vec![session(1, "shell", None), session(2, "lead", Some("codex"))];
    act(&mut app, ReviewAction::AllNotes);
    key(&mut app, Key::Char('s'));
    let screen = |app: &mut App, width, height| {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let frame = terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
        let rows = frame.buffer.content.chunks(width.into());
        rows.map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
    };
    let rows = screen(&mut app, 120, 24);
    let row = |text: &str| {
        let found = rows.iter().position(|r| r.contains(text));
        found.unwrap_or_else(|| panic!("{text}: {rows:#?}"))
    };
    assert!(row("◉ lead") < row("○ shell"));
    assert!(row("a.rs:2") < row("> two") && row("> two") < row("Explain this"));
    // The smallest window still shows the choice, the text and the buttons.
    let rows = screen(&mut app, 44, 10).join("\n");
    assert!(rows.contains("lead") && rows.contains("Press Enter") && rows.contains("Send"));
    click_at(&mut app, Action::Review(ReviewAction::Notes(Choice::Enter)));
    assert!(!app.notes.enter);
}

fn click_at(app: &mut App, target: Action) {
    let mut targets = app.layout.targets.iter();
    let area = targets.find(|(_, a)| *a == target).unwrap().0;
    app.handle(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: area.x,
        row: area.y,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
}

#[test]
fn the_choice_of_what_to_review_fills_in_while_it_is_open() {
    let (_temp, mut app) = window();
    // The Files panel is open, so nothing has read the changes yet.
    assert!(app.current().changes.items.is_empty());
    key(&mut app, Key::Char('A'));
    read_git(&mut app);
    let end = Instant::now() + Duration::from_secs(60);
    let screen = loop {
        app.tick();
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let frame = terminal.draw(|f| app.layout = ui::draw(f, &app)).unwrap();
        let cells = frame.buffer.content.iter();
        let text: String = cells.map(|c| c.symbol()).collect();
        if text.contains("first") && text.contains("All changes") {
            break text;
        }
        assert!(Instant::now() < end, "{text}");
        std::thread::yield_now();
    };
    assert!(screen.contains("3 files"), "{screen}");
    assert!(screen.contains("Untracked · 1 file"));
    for c in "first".chars() {
        key(&mut app, Key::Char(c));
    }
    key(&mut app, Key::Enter);
    let Some(Page::Review(scope)) = app.current().page().cloned() else {
        panic!("a review opens");
    };
    assert!(matches!(scope.set, Set::Commit(_)));
}

/// A repository with one long file: a change of white space in line 5 and
/// other changes in lines 50 and 80.
fn long_window() -> (tempfile::TempDir, App) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("repo");
    fs::create_dir(&root).unwrap();
    let text = |edits: [&str; 3]| {
        let lines = (1..=120).map(|i| match i {
            5 => format!("{}\n", edits[0]),
            50 => format!("{}\n", edits[1]),
            80 => format!("{}\n", edits[2]),
            i => format!("line {i}\n"),
        });
        lines.collect::<String>()
    };
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("a.rs"), text(["five five", "fifty", "eighty"])).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    let edits = ["    five  five", "FIFTY", "EIGHTY"];
    fs::write(root.join("a.rs"), text(edits)).unwrap();
    let mut app = App::new(vec![root]).unwrap();
    app.notes.folder = Some(temp.path().join("state"));
    draw(&mut app, 120, 24);
    (temp, app)
}

#[test]
fn unchanged_lines_unfold_by_pointer_and_keyboard_and_fold_again() {
    let (_temp, mut app) = long_window();
    open(&mut app, Set::Changes);
    let state = |app: &App| {
        let file = &app.view(0).unwrap().document().unwrap().files()[0];
        (file.lines.len(), file.hunks.len(), file.hash)
    };
    let (lines, hunks, hash) = state(&app);
    assert_eq!((lines, hunks), (24, 3));
    act(&mut app, ReviewAction::End(false));
    // The gap above the second hunk is 38 lines.
    let up = Action::Review(ReviewAction::Unfold(0, 0, 1, Reach::Up));
    click(&mut app, up);
    // The next read brings the lines. What is on screen stays until then.
    assert_eq!(state(&app).0, 24);
    assert!(app.is_waiting());
    read_git(&mut app);
    assert_eq!(state(&app), (44, 3, hash));
    draw(&mut app, 120, 24);
    // What is left opens as one.
    click(
        &mut app,
        Action::Review(ReviewAction::Unfold(0, 0, 1, Reach::All)),
    );
    read_git(&mut app);
    assert_eq!(state(&app), (62, 2, hash));

    // Enter on the row of a gap does the same, and on lines it moves on.
    let row = |app: &App, spot| app.view(0).unwrap().drawn().find(spot);
    draw(&mut app, 120, 24);
    let at = row(&app, Spot::Hunk(0, 1));
    app.look(Some(0), |view| view.point(at, None, false));
    press(&mut app, Key::Enter);
    read_git(&mut app);
    draw(&mut app, 120, 24);
    assert_eq!(state(&app).1, 1);
    let cursor = app.view(0).unwrap().cursor();
    let number = |spot| match spot {
        Spot::Line(f, l) => app.view(0).unwrap().document().unwrap().files()[f].lines[l].new,
        _ => None,
    };
    // Reading goes on at the first line that was not there.
    assert_eq!(number(cursor), Some(54));
    let at = row(&app, Spot::Below(0));
    app.look(Some(0), |view| view.point(at, None, false));
    press(&mut app, Key::Enter);
    read_git(&mut app);
    draw(&mut app, 120, 24);
    let file = |app: &App| app.view(0).unwrap().document().unwrap().files()[0].below();
    assert_eq!(file(&app), Some(17));

    press(&mut app, Key::Char('Z'));
    read_git(&mut app);
    assert_eq!((state(&app).0, file(&app)), (123, Some(0)));
    press(&mut app, Key::Char('Z'));
    read_git(&mut app);
    draw(&mut app, 120, 24);
    assert_eq!(state(&app), (24, 3, hash));
}

#[test]
fn hidden_white_space_is_said_and_notes_and_marks_see_the_file() {
    let (_temp, mut app) = long_window();
    open(&mut app, Set::Changes);
    act(&mut app, ReviewAction::Space(0));
    read_git(&mut app);
    let lines = screen(&mut app, 120, 24);
    let has = |lines: &[String], text: &str| lines.iter().any(|l| l.contains(text));
    assert!(
        has(&lines, "White space changes hidden in 1 line"),
        "{lines:?}"
    );
    assert!(has(&lines, "Space hidden"), "{lines:?}");
    assert!(!has(&lines, "five") && has(&lines, "FIFTY"), "{lines:?}");
    assert!(has(&lines, "+3 −3"), "{lines:?}");
    // A mark holds for the file with and without them.
    press(&mut app, Key::Char('m'));
    act(&mut app, ReviewAction::Space(0));
    read_git(&mut app);
    draw(&mut app, 120, 24);
    assert!(app.view(0).unwrap().folded(Path::new("a.rs")));
    press(&mut app, Key::Char('m'));

    // The line is there again when it is unfolded, with its text of now.
    act(&mut app, ReviewAction::Space(0));
    press(&mut app, Key::Char('Z'));
    read_git(&mut app);
    draw(&mut app, 120, 24);
    let row = {
        let view = app.view(0).unwrap();
        let file = &view.document().unwrap().files()[0];
        let line = file.lines.iter().position(|l| l.text.contains("five"));
        view.drawn().find(Spot::Line(0, line.unwrap()))
    };
    for (side, code) in [(Side::New, "    five  five"), (Side::Old, "five five")] {
        app.look(Some(0), |view| view.point(row, Some(side), false));
        assert_eq!(app.view(0).unwrap().place().unwrap().code, [code]);
    }
    // The choice belongs to the tab and is kept with it.
    assert!(app.current().tabs[0].text_view.hide_space);
    act(&mut app, ReviewAction::Look(0));
    let lines = screen(&mut app, 44, 10);
    assert!(has(&lines, "Show white space changes"), "{lines:?}");
    key(&mut app, Key::Esc);
}

#[test]
fn enter_in_the_list_opens_a_diff_and_then_goes_into_it_and_a_note_says_what_it_needs() {
    let (_temp, mut app) = window();
    press(&mut app, Key::Char('3'));
    press(&mut app, Key::Down);
    press(&mut app, Key::Enter);
    assert!(app.focus_right && !app.reading());
    // A note has no line yet. It asks for one in the diff.
    let said = app.act(Action::Review(ReviewAction::Note(0))).unwrap_err();
    assert!(
        said.contains("Choose a line") && said.contains('C'),
        "{said}"
    );
    assert!(app.reading());
    press(&mut app, Key::Char('3'));
    assert!(!app.reading());
    press(&mut app, Key::Enter);
    assert!(app.reading());
}
