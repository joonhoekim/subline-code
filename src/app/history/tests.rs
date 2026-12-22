use crate::{
    app::HistoryAction, background::Job, changes::load::Set, history::HistoryJob, testing::*,
};
use std::time::{Duration, Instant};

fn window() -> (tempfile::TempDir, App) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    git(&base, &["init", "-q", "-b", "main", "repo"]);
    fs::create_dir(root.join("src")).unwrap();
    for i in 1..=20 {
        fs::write(root.join("src/a.rs"), format!("version {i}\n")).unwrap();
        fs::write(root.join("b.md"), format!("text {}\n", i / 10)).unwrap();
        git(&root, &["add", "-A"]);
        let message = format!("Change {i}\n\nThe reason of {i}.");
        git(&root, &["commit", "-q", "--no-gpg-sign", "-m", &message]);
    }
    let mut app = App::new(vec![root]).unwrap();
    app.notes.folder = Some(base.join("state"));
    draw(&mut app, 120, 30);
    (temp, app)
}

/// Let the readers finish what the window waits for.
fn settle(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        app.tick();
        draw(app, width, height);
        if HistoryJob::urgent(app) {
            let reply = HistoryJob::visible(app).unwrap().read();
            HistoryJob::apply(reply, app);
        } else if !app.waits() {
            return screen(app, width, height);
        } else if app.is_waiting() {
            crate::sync::read_git(app);
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|l| l.contains(text))
}

#[test]
fn the_history_shows_commits_and_leads_to_their_changes() {
    let (_temp, mut app) = window();
    // The list of what to review ends with it. H opens it as well.
    app.act(Action::Review(crate::app::ReviewAction::Choose))
        .unwrap();
    for c in "all commits".chars() {
        key(&mut app, Key::Char(c));
    }
    key(&mut app, Key::Enter);
    assert!(matches!(app.current().page(), Some(Page::History(_))));
    key(&mut app, Key::Char('H'));
    let lines = settle(&mut app, 120, 30);
    assert!(has(&lines, "● [main] Change 20"), "{lines:?}");
    assert!(has(&lines, "The reason of 20."), "{lines:?}");
    key(&mut app, Key::Down);
    let lines = settle(&mut app, 120, 30);
    assert!(has(&lines, "The reason of 19."), "{lines:?}");
    // The search has the keys until Enter.
    key(&mut app, Key::Char('/'));
    for c in "reason author:nobody".chars() {
        key(&mut app, Key::Char(c));
    }
    key(&mut app, Key::Enter);
    let lines = settle(&mut app, 120, 30);
    assert!(has(&lines, "No commits match"), "{lines:?}");
    key(&mut app, Key::Esc);
    settle(&mut app, 120, 30);
    click(&mut app, Action::History(HistoryAction::Row(3)));
    let id = app.history().unwrap().1.selected().unwrap().id.to_string();
    key(&mut app, Key::Enter);
    let Some(Page::Review(scope)) = app.current().page().cloned() else {
        panic!("the changes of the commit");
    };
    assert_eq!(scope.set, Set::Commit(id.clone()));
    let lines = settle(&mut app, 120, 30);
    assert!(
        has(&lines, "+version 17") || has(&lines, "+ version 17"),
        "{lines:?}"
    );
    // And back from the changes to the message, also in a small window.
    let tab = app.current().active.unwrap();
    app.act(Action::History(HistoryAction::Commit(tab)))
        .unwrap();
    let lines = settle(&mut app, 44, 10);
    assert!(has(&lines, "Change 17"), "{lines:?}");
    key(&mut app, Key::Char(' '));
    let lines = settle(&mut app, 44, 10);
    assert!(app.history().unwrap().1.message.is_none());
    assert!(has(&lines, "Change 16"), "{lines:?}");
}

#[test]
fn a_file_has_its_own_history_that_opens_at_the_file() {
    let (_temp, mut app) = window();
    let path = app.current().tree.root.join("b.md");
    app.open_file(&path, None).unwrap();
    settle(&mut app, 120, 30);
    app.act(Action::History(HistoryAction::File(0))).unwrap();
    let lines = settle(&mut app, 120, 30);
    assert!(
        has(&lines, "3 commits") && has(&lines, "path:b.md"),
        "{lines:?}"
    );
    key(&mut app, Key::Enter);
    settle(&mut app, 120, 30);
    let tab = app.current().active.unwrap();
    let view = app.view(tab).unwrap();
    let file = &view.document().unwrap().files()[view.file().unwrap()];
    assert_eq!(file.path, std::path::Path::new("b.md"));
    // The diff leads to the history of the file at its cursor.
    app.act(Action::History(HistoryAction::File(tab))).unwrap();
    let lines = settle(&mut app, 120, 30);
    assert!(has(&lines, "path:b.md"), "{lines:?}");
}

#[test]
fn a_worktree_begins_at_the_selected_commit() {
    let (_temp, mut app) = window();
    key(&mut app, Key::Char('H'));
    settle(&mut app, 120, 30);
    key(&mut app, Key::Down);
    let id = app.history().unwrap().1.selected().unwrap().id.to_string();
    key(&mut app, Key::Char('W'));
    let form = app.overlay.get::<crate::add::Form>().unwrap();
    assert_eq!(&*form.request.base, id);
    key(&mut app, Key::Esc);
    // The menu of a row is about that row.
    draw(&mut app, 120, 30);
    let row = Action::History(HistoryAction::Row(5));
    let (area, _) = app.layout.targets.iter().find(|(_, a)| *a == row).unwrap();
    let at = area.as_position();
    app.point_for_menu(at);
    app.open_menu(at);
    assert_eq!(app.history().unwrap().1.list.index, 5);
    let lines = screen(&mut app, 120, 30);
    assert!(has(&lines, "New worktree from here"), "{lines:?}");
}
