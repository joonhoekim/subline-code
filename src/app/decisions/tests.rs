use crate::{
    app::DecisionAction,
    decisions::{
        Item, Questions,
        card::Card,
        questions::{Draft, State},
        requests::Request,
    },
    testing::*,
};

/// A window on two folders, with a place for questions.
fn window(temp: &Path) -> (App, Questions) {
    let roots = ["one", "two"].map(|name| temp.join(name));
    for root in &roots {
        fs::create_dir(root).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["commit", "-q", "--allow-empty", "-m", "x"]);
    }
    let mut app = App::from_paths(roots.to_vec(), true).unwrap();
    let store = Questions::at(&temp.join("state"));
    app.board.store = Some(store.clone());
    // Keys count only once the window was drawn.
    draw(&mut app, 120, 24);
    (app, store)
}

fn ask(app: &mut App, store: &Questions, root: &Path, text: &str, options: &[&str]) -> u64 {
    let id = store
        .ask(Draft {
            root: root.canonicalize().unwrap(),
            text: text.into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            recommended: options.len().checked_sub(1),
            ..Default::default()
        })
        .unwrap();
    app.board.questions = store.read().unwrap().questions;
    id
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
    let cells = terminal.backend().buffer().content.iter();
    let text: String = cells.map(|c| c.symbol()).collect();
    text
}

fn settle(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(60);
    while app.overlay.has(|o| o.waits()) {
        app.tick();
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn state(store: &Questions, id: u64) -> State {
    store.read().unwrap().get(id).unwrap().state.clone()
}

#[test]
fn a_question_is_noticed_at_its_worktree_and_takes_nothing_away() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, store) = window(temp.path());
    let before = (app.selected, app.focus_right);
    assert!(!screen(&mut app, 120, 24).contains("for you"));
    key(&mut app, Key::Char('W'));
    assert!(!app.overlay.is_open(), "nothing waits");
    let other = temp.path().join("two");
    ask(&mut app, &store, &other, "Second?", &[]);
    app.tick();
    assert!(!app.overlay.is_open());
    assert_eq!((app.selected, app.focus_right), before);
    for (width, height) in [(120, 24), (44, 10)] {
        assert!(screen(&mut app, width, height).contains("1 for you"));
    }
    // The count beside the row names the other worktree.
    let two = app.tree_of(&other.canonicalize().unwrap()).unwrap();
    assert_ne!(two, app.selected);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Decisions(DecisionAction::At(two)));
    let card = app.overlay.get::<Card>().unwrap();
    assert_eq!(card.item.summary(), "Second?");
    assert_eq!(app.selected, before.0);
}

#[test]
fn an_answer_is_picked_then_sent_and_the_card_closes() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, store) = window(temp.path());
    let root = app.current().tree.root.clone();
    let id = ask(
        &mut app,
        &store,
        &root,
        "Which\u{202e} tab?",
        &["Left", "Right"],
    );
    let text = screen(&mut app, 120, 24);
    assert!(text.contains(" ?  Which\\u{202e} tab?"), "{text}");
    key(&mut app, Key::Char('W'));
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("Right  (recommended)"), "{text}");
    // Nothing is chosen for the user.
    key(&mut app, Key::Enter);
    assert_eq!(state(&store, id), State::Open);
    key(&mut app, Key::Char('2'));
    key(&mut app, Key::Char('1'));
    assert_eq!(state(&store, id), State::Open);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Submit);
    settle(&mut app);
    assert!(!app.overlay.is_open());
    assert_eq!(state(&store, id), State::Answered("Left".into()));
    assert_eq!(app.board.count(), 0);
}

#[test]
fn words_of_the_user_are_an_answer_or_a_reason_and_escape_goes_back_one_step() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, store) = window(temp.path());
    let root = app.current().tree.root.clone();
    let first = ask(&mut app, &store, &root, "One?", &["a"]);
    let second = ask(&mut app, &store, &root, "Two?", &[]);
    key(&mut app, Key::Char('W'));
    draw(&mut app, 60, 16);
    key(&mut app, Key::Char('w'));
    app.handle(Event::Paste("both\nnow 1".into())).unwrap();
    key(&mut app, Key::Esc);
    assert!(app.overlay.is_open());
    key(&mut app, Key::Char('w'));
    draw(&mut app, 60, 16);
    key(&mut app, Key::Char('x'));
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert_eq!(state(&store, first), State::Answered("both now 1x".into()));
    key(&mut app, Key::Char('W'));
    draw(&mut app, 60, 16);
    key(&mut app, Key::Char('x'));
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert_eq!(state(&store, second), State::Declined("".into()));
}

#[test]
fn a_long_question_is_read_to_its_end_before_an_answer() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, store) = window(temp.path());
    let root = app.current().tree.root.clone();
    let long: Vec<_> = (0..20).map(|i| format!("line {i}")).collect();
    let id = ask(&mut app, &store, &root, &long.join("\n"), &["yes"]);
    key(&mut app, Key::Char('W'));
    key(&mut app, Key::Char('1'));
    let mut presses = 0;
    while app.overlay.has(|o| !o.waits()) {
        draw(&mut app, 44, 10);
        key(&mut app, Key::Enter);
        presses += 1;
        assert!(presses < 20);
    }
    assert!(presses > 3, "{presses}");
    settle(&mut app);
    assert_eq!(state(&store, id), State::Answered("yes".into()));
}

#[test]
fn a_question_that_ended_elsewhere_says_so_and_takes_no_answer() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, store) = window(temp.path());
    let root = app.current().tree.root.clone();
    let id = ask(&mut app, &store, &root, "Gone?", &["a"]);
    ask(&mut app, &store, &root, "Next?", &["b"]);
    key(&mut app, Key::Char('W'));
    key(&mut app, Key::Char('1'));
    draw(&mut app, 120, 24);
    // Withdrawn, and the window has not read it yet: the file decides.
    store.withdraw(id).unwrap();
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert!(app.error.as_ref().unwrap().contains("withdrawn"));
    app.board.questions = store.read().unwrap().questions;
    app.tick();
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("No longer asked"), "{text}");
    key(&mut app, Key::Char('n'));
    let card = app.overlay.get::<Card>().unwrap();
    assert!(matches!(&card.item, Item::Question(q) if q.text == "Next?"));
}

fn request(root: &Path, id: u64, command: &str) -> Request {
    Request {
        pending: subline_terminal_proto::Pending {
            id,
            asked: subline_terminal_proto::Permission {
                session: subline_terminal_proto::SessionId(3),
                agent: "claude".into(),
                tool: "Bash".into(),
                input: serde_json::json!({ "command": command }).to_string(),
                always: vec!["Always allow make".into()],
                questions: vec![],
                cwd: None,
            },
            name: "builder".into(),
            since_ms: 1,
            until_ms: u64::MAX,
        },
        root: root.into(),
    }
}

#[test]
fn a_permission_shows_all_of_its_command_and_enter_alone_allows_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, _) = window(temp.path());
    let root = app.current().tree.root.join("sub");
    let long = format!("echo {}; rm -rf \u{202e}/tmp/x\n\tsecond", "a ".repeat(60));
    app.board.requests = vec![request(&root, 7, &long)];
    let text = screen(&mut app, 120, 24);
    assert!(
        text.contains("1 for you") && text.contains("Bash: echo a a"),
        "{text}"
    );
    key(&mut app, Key::Char('W'));
    let text = screen(&mut app, 100, 30);
    for part in [
        "claude asks to use Bash in builder",
        "rm -rf \\u{202e}/tmp/x",
        "→second",
        "Allow this once",
        "Always allow make",
        "Choose with 1 to 2",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("Write"), "{text}");
    for code in [Key::Enter, Key::Char('w'), Key::Enter] {
        key(&mut app, code);
        assert!(!app.overlay.has(|o| o.waits()));
    }
    // There is no daemon here, so nothing is sent and the card says so.
    key(&mut app, Key::Char('1'));
    draw(&mut app, 100, 30);
    key(&mut app, Key::Enter);
    settle(&mut app);
    assert!(app.error.as_ref().unwrap().starts_with("Not sent"));
    assert!(app.overlay.is_open());
}

#[test]
fn a_tool_with_a_long_name_is_named_whole_in_a_small_window() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, _) = window(temp.path());
    let root = app.current().tree.root.clone();
    let mut asks = request(&root, 7, "make");
    asks.pending.asked.tool = "mcp__records_of_the_company__delete_everything".into();
    app.board.requests = vec![asks];
    key(&mut app, Key::Char('W'));
    let mut seen = String::new();
    for _ in 0..12 {
        seen += &screen(&mut app, 46, 12).replace(['│', ' '], "");
        key(&mut app, Key::Down);
    }
    assert!(seen.contains("delete_everything"), "{seen}");
}

#[test]
fn another_request_under_the_same_number_does_not_take_the_answer() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, _) = window(temp.path());
    let root = app.current().tree.root.clone();
    app.board.requests = vec![request(&root, 7, "make")];
    key(&mut app, Key::Char('W'));
    key(&mut app, Key::Char('1'));
    draw(&mut app, 100, 30);
    app.board.requests = vec![request(&root, 7, "make clean")];
    app.tick();
    assert!(screen(&mut app, 100, 30).contains("No longer asked"));
    key(&mut app, Key::Enter);
    assert!(!app.overlay.has(|o| o.waits()));
}
