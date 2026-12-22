use super::*;
use crate::{
    background::Job,
    forge::{
        issues::{IssueJob, IssueUpdate},
        pulls::PullJob,
    },
    testing::*,
};
use ratatui::{Terminal, backend::TestBackend};
use subline_forge::{
    Change, Issue, Kind, Repo,
    change::{Check, Checks, Outcome, Review, State},
    clock,
};

fn repo() -> Repo {
    Repo {
        kind: Kind::GitHub,
        host: "github.com".into(),
        path: "o/r".into(),
    }
}

fn project(root: &Path) -> App {
    git(root, &["init", "-q", "-b", "topic"]);
    git(
        root,
        &["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "a"],
    );
    App::new(vec![root.to_owned()]).unwrap()
}

fn change() -> Change {
    Change {
        number: 7,
        title: "창 크기를 고친다".into(),
        url: "https://github.com/o/r/pull/7".into(),
        repo: "o/r".into(),
        author: "ann".into(),
        state: State::Open,
        branch: "topic".into(),
        source: Some("o/r".into()),
        base: "main".into(),
        head: "abc".into(),
        checks: Checks {
            outcome: Some(Outcome::Failed),
            total: 3,
            pending: 0,
            failing: vec![Check {
                id: "1".into(),
                name: "CI / lint".into(),
                url: "https://github.com/o/r/runs/1".into(),
            }],
            ended: None,
        },
        review: Review::ChangesRequested,
        unresolved: 2,
        conflict: Some(false),
        editable: true,
        updated: 0,
    }
}

fn issue(number: u64) -> Issue {
    Issue {
        number,
        title: format!("Crash {number}"),
        url: format!("https://github.com/o/r/issues/{number}"),
        open: true,
        author: "ann".into(),
        labels: vec!["bug".into()],
        assignees: vec![],
        updated: 0,
        body: (1..60).map(|i| format!("line {i}\n")).collect(),
        comments: vec![],
        more_comments: false,
    }
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|f| app.layout = crate::ui::draw(f, app))
        .unwrap();
    let rows = frame.buffer.content.chunks(usize::from(width));
    let rows = rows.map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n");
    rows.collect()
}

fn know(app: &mut App, change: Change) {
    let tree = app.current().tree.clone();
    let project = app.forge.pulls.projects.entry(tree.project).or_default();
    project.changes.insert(tree.root, change);
    project.repo = Some(repo());
    project.checked = Some(clock::now());
}

#[test]
fn a_mark_opens_the_page_with_failing_checks_and_the_setting_hides_it() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    know(&mut app, change());
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("#7 ×"), "{text}");
    click(&mut app, Action::Forge(ForgeAction::PullOf(0)));
    assert_eq!(app.current().page(), Some(&Page::Pull));
    for (width, review) in [(120, "changes requested"), (44, "Review    changes")] {
        let text = screen(&mut app, width, 20);
        for part in ["× CI / lint", "1 of 3", review, "2 unresolved"] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }
    // The smallest window scrolls to the rest.
    screen(&mut app, 44, 10);
    for _ in 0..20 {
        app.scroll(3);
    }
    let text = screen(&mut app, 44, 10);
    assert!(text.contains("+ Link"), "{text}");
    let mut off = change();
    off.title = "x".into();
    know(&mut app, off);
    app.preferences.choose(&crate::forge::PULLS, 0);
    assert!(!screen(&mut app, 120, 24).contains("#7 ×"));
    // The page still asks, because the user opened it.
    assert!(PullJob::visible(&app).is_some());
    key(&mut app, Key::Char('0'));
    app.current_mut().active = None;
    screen(&mut app, 120, 24);
    assert!(PullJob::visible(&app).is_none());
}

#[test]
fn a_problem_stays_beside_the_last_known_state_with_the_command_that_fixes_it() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    know(&mut app, change());
    let tree = app.current().tree.project.clone();
    let project = app.forge.pulls.projects.get_mut(&tree).unwrap();
    project.checked = Some(clock::now() - 600);
    project.problem = Some(subline_forge::Problem::NotLoggedIn {
        kind: Kind::GitHub,
        host: "github.com".into(),
    });
    screen(&mut app, 120, 30);
    key(&mut app, Key::Char('R'));
    let text = screen(&mut app, 120, 30);
    for part in [
        "CI / lint",
        "gh auth login --hostname github.com",
        "10m ago",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn issues_are_chosen_with_keys_and_long_ones_scroll() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('I'));
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("Asking the service"), "{text}");
    assert!(IssueJob::visible(&app).is_some());
    let project = app.current().tree.project.clone();
    let query = app.forge.issues.list(&project).query.clone();
    let answer = Ok((repo(), vec![issue(3), issue(2), issue(1)]));
    let update = IssueUpdate::List(project.clone(), Box::new(query), answer);
    assert!(IssueJob::apply(update, &mut app));
    assert!(IssueJob::visible(&app).is_none(), "an answer rests");
    let text = screen(&mut app, 44, 10);
    assert!(text.contains("#3") && text.contains("Crash 1"), "{text}");
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert_eq!(app.current().page(), Some(&Page::Issue(2)));
    let key_of = (project, 2);
    let update = IssueUpdate::One(key_of, Box::new(Ok((repo(), issue(2)))));
    assert!(IssueJob::apply(update, &mut app));
    let text = screen(&mut app, 80, 20);
    assert!(
        text.contains("line 1 ") && !text.contains("line 59"),
        "{text}"
    );
    for _ in 0..40 {
        app.scroll(3);
    }
    let text = screen(&mut app, 80, 20);
    assert!(text.contains("line 59"), "{text}");
}

#[test]
fn a_search_replaces_the_query_and_a_link_is_stored_from_the_page() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('I'));
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('/'));
    app.handle(Event::Paste("crash label:bug is:closed".into()))
        .unwrap();
    key(&mut app, Key::Enter);
    let project = app.current().tree.project.clone();
    let query = &app.forge.issues.list(&project).query;
    assert_eq!(
        (query.words.as_str(), query.which),
        ("crash", Which::Closed)
    );
    assert_eq!(query.labels, ["bug"]);

    know(&mut app, change());
    key(&mut app, Key::Char('R'));
    screen(&mut app, 120, 30);
    click(&mut app, Action::Forge(ForgeAction::AddLink));
    app.handle(Event::Paste("nonsense".into())).unwrap();
    assert!(app.handle(Event::Key(Key::Enter.into())).is_err());
    app.handle(Event::Key(crossterm::event::KeyEvent::new(
        Key::Char('u'),
        crossterm::event::KeyModifiers::CONTROL,
    )))
    .unwrap();
    app.handle(Event::Paste("#12".into())).unwrap();
    key(&mut app, Key::Enter);
    let root = app.current().tree.root.clone();
    assert_eq!(links::read(&root).unwrap()[0].label(), "o/r#12");
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("o/r#12"), "{text}");
    click(&mut app, Action::Forge(ForgeAction::Unlink(0)));
    assert!(links::read(&root).unwrap().is_empty());
}

#[test]
fn an_issue_is_handed_over_by_its_address_and_the_form_keeps_the_brief() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let mut app = project(&root);
    app.stores = crate::project_settings::Stores::at(temp.path());
    app.show_forge(Page::Issue(2)).unwrap();
    assert!(!screen(&mut app, 120, 24).contains("Hand to an agent"));
    let of = (app.current().tree.project.clone(), 2);
    let update = IssueUpdate::One(of, Box::new(Ok((repo(), issue(2)))));
    assert!(IssueJob::apply(update, &mut app));
    app.hands.agents = vec![crate::agents::catalog::Agent {
        prompt: crate::agents::catalog::Prompt::Argument,
        ..agent_named("no-such-agent")
    }];
    screen(&mut app, 120, 24);
    click(&mut app, Action::Hand(HandAction::Issue(2)));
    let end = Instant::now() + Duration::from_secs(60);
    while app.overlay.has(|o| o.waits()) {
        assert!(Instant::now() < end);
        app.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("https://github.com/o/r/issues/2"), "{text}");
    assert!(!text.contains("line 1"), "arguments are public: {text}");
    let mut form = add::Form::new(app.current().tree.clone(), app.stores.clone());
    form.hand(app.hands.agents[0].clone(), "First line\nsecond".into());
    assert!(form.request.asks);
    app.overlay.open(form);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains("Task      First line") && text.contains("no-such-agen"),
        "{text}"
    );
    // A service that does not answer costs nobody the brief.
    let agent = app.hands.agents[0].clone();
    app.start_on_issue(2, agent, "First line\nsecond".into());
    let escape = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Esc);
    app.handle(Event::Key(escape)).unwrap();
    let form = app.overlay.get::<add::Form>().unwrap();
    assert_eq!(form.brief.as_deref(), Some("First line\nsecond"));
}
