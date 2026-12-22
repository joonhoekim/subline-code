use crate::{
    app::{BlameAction, ReviewAction},
    background::Job,
    blame::{BlameJob, Version},
    changes::load::{Scope, Set},
    diff::Spot,
    testing::*,
};
use std::time::{Duration, Instant};

fn window() -> (tempfile::TempDir, App) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    git(&base, &["init", "-q", "-b", "main", "repo"]);
    let text = |edit: &str| {
        let line = |i| match i {
            30 => format!("{edit}\n"),
            i => format!("line {i}\n"),
        };
        (1..=40).map(line).collect::<String>()
    };
    for edit in ["thirty", "THIRTY"] {
        fs::write(root.join("a.rs"), text(edit)).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "--no-gpg-sign", "-m", edit]);
    }
    let edited = text("again");
    fs::write(root.join("a.rs"), edited).unwrap();
    let mut app = App::new(vec![root]).unwrap();
    app.notes.folder = Some(base.join("state"));
    draw(&mut app, 120, 24);
    (temp, app)
}

fn settle(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        app.tick();
        draw(app, width, height);
        if BlameJob::urgent(app) {
            let reply = BlameJob::visible(app).unwrap().read();
            BlameJob::apply(reply, app);
        } else if app.is_waiting() {
            crate::sync::read_git(app);
        } else if !app.waits() {
            return screen(app, width, height);
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|l| l.contains(text))
}

#[test]
fn a_line_of_a_file_leads_to_its_commit_and_to_the_version_before() {
    let (_temp, mut app) = window();
    let path = app.current().tree.root.join("a.rs");
    let place = crate::files::Place::line(30);
    app.open_file(&path, Some(place)).unwrap();
    settle(&mut app, 120, 24);
    click(&mut app, Action::Blame(BlameAction::Tab(0)));
    let lines = settle(&mut app, 120, 24);
    let (_, commit, line) = app.blamed().unwrap();
    assert_eq!((&*commit.summary, line), ("thirty", 31));
    assert!(has(&lines, "│ 31 line 31"), "{lines:?}");
    // The line above has an edit that no commit has.
    key(&mut app, Key::Up);
    let lines = settle(&mut app, 44, 10);
    assert!(has(&lines, "Not committed yet"), "{lines:?}");
    assert!(app.act(Action::Blame(BlameAction::Open)).is_err());
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(
        matches!(app.current().page(), Some(Page::Review(s)) if matches!(s.set, Set::Commit(_)))
    );

    // An edit in the file is seen, and the cursor stays on its line.
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("new\n{text}")).unwrap();
    app.act(Action::Tabs(crate::app::TabAction::Select(1)))
        .unwrap();
    draw(&mut app, 120, 24);
    let reply = BlameJob::visible(&app).unwrap().read();
    BlameJob::apply(reply, &mut app);
    settle(&mut app, 120, 24);
    assert_eq!(app.blamed().unwrap().2, 31);
}

#[test]
fn a_line_of_a_diff_is_explained_in_its_own_version() {
    let (_temp, mut app) = window();
    let scope = Scope {
        dir: Default::default(),
        set: Set::Changes,
    };
    app.open_review(scope).unwrap();
    draw(&mut app, 120, 24);
    crate::sync::read_git(&mut app);
    settle(&mut app, 120, 24);
    let line = |app: &App, text: &str| {
        let file = &app.view(0).unwrap().document().unwrap().files()[0];
        file.lines.iter().position(|l| &*l.text == text).unwrap()
    };
    let removed = line(&app, "THIRTY");
    app.look(Some(0), |view| view.go_to(Spot::Line(0, removed)));
    app.act(Action::Blame(BlameAction::Tab(0))).unwrap();
    settle(&mut app, 120, 24);
    let (subject, commit, line) = app.blamed().unwrap();
    assert_eq!(subject.version, Version::Index);
    assert_eq!((&*commit.summary, line), ("THIRTY", 30));
    // Further back, the line had other words.
    key(&mut app, Key::Char('p'));
    let lines = settle(&mut app, 120, 24);
    let (subject, commit, _) = app.blamed().unwrap();
    assert!(matches!(subject.version, Version::Commit(_)));
    assert_eq!(&*commit.summary, "thirty");
    assert!(has(&lines, "│ 30 thirty"), "{lines:?}");
    assert!(app.act(Action::Blame(BlameAction::Before)).is_err());
    // The menu of a diff still fits in the smallest window.
    app.act(Action::Tabs(crate::app::TabAction::Select(0)))
        .unwrap();
    draw(&mut app, 44, 10);
    app.act(Action::Review(ReviewAction::Menu(0))).unwrap();
    let lines = screen(&mut app, 44, 10);
    assert!(
        has(&lines, "Blame this line") && has(&lines, "Diff view"),
        "{lines:?}"
    );
}
