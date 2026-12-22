use super::*;
use crate::testing::*;

fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(app) {
        assert!(Instant::now() < end, "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn listed(app: &App) -> bool {
    app.overlay.get::<Dialog>().is_some_and(|d| !d.waits())
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, App) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    for name in ["src/alpha.rs", "src/beta.rs", "build.log"] {
        fs::write(root.join(name), "text\n".repeat(80)).unwrap();
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    (dir, root, app)
}

fn press(app: &mut App, code: Key, modifiers: KeyModifiers) {
    app.handle(Event::Key(KeyEvent::new(code, modifiers)))
        .unwrap();
}

#[test]
fn a_file_opens_by_key_at_the_line_of_pasted_output_even_before_the_list_is_ready() {
    let (_dir, root, mut app) = fixture();
    press(&mut app, Key::Char('p'), KeyModifiers::CONTROL);
    app.handle(Event::Paste(
        "error: no\n  --> src/beta.rs:60:2\n   |\n".into(),
    ))
    .unwrap();
    key(&mut app, Key::Enter);
    wait(&mut app, |app| !app.overlay.is_open());
    assert_eq!(
        app.current().page(),
        Some(&Page::File(root.join("src/beta.rs")))
    );
    draw(&mut app, 120, 24);
    let top = app.current().files.top();
    assert!((40..60).contains(&top), "{top}");
    assert!(!app.focus_right);
}

#[test]
fn a_file_opens_by_pointer_and_recent_files_come_first() {
    let (_dir, root, mut app) = fixture();
    click(&mut app, Action::Files(FileAction::Open));
    wait(&mut app, listed);
    draw(&mut app, 44, 10);
    let rows = |app: &App| {
        let dialog = app.overlay.get::<Dialog>().unwrap();
        let rows = dialog.found.rows.iter();
        rows.map(|r| r.text.clone()).collect::<Vec<_>>()
    };
    assert_eq!(rows(&app), [".gitignore", "src/alpha.rs", "src/beta.rs"]);
    click(&mut app, Action::QuickOpen(Choice::Ignored));
    wait(&mut app, listed);
    assert!(rows(&app).contains(&"build.log".into()));
    click(&mut app, Action::QuickOpen(Choice::Ignored));
    wait(&mut app, listed);
    draw(&mut app, 120, 24);
    click(&mut app, Action::QuickOpen(Choice::Row(2)));
    assert_eq!(
        app.current().page(),
        Some(&Page::File(root.join("src/beta.rs")))
    );
    app.open_file(&root.join("src/alpha.rs"), None).unwrap();

    app.act(Action::Files(FileAction::Open)).unwrap();
    wait(&mut app, listed);
    // The file on screen comes after the one before it.
    assert_eq!(rows(&app), ["src/beta.rs", "src/alpha.rs", ".gitignore"]);
    draw(&mut app, 120, 24);
    click(&mut app, Action::QuickOpen(Choice::Close));
    assert!(!app.overlay.is_open());
}

#[test]
fn a_file_that_cannot_be_shown_leaves_the_tabs_as_they_were() {
    let (_dir, root, mut app) = fixture();
    fs::write(root.join("picture"), [0, 1]).unwrap();
    app.open_file(&root.join("src/alpha.rs"), None).unwrap();
    assert!(app.open_file(&root.join("picture"), None).is_err());
    assert_eq!(app.current().tabs.len(), 1);
    assert_eq!(
        app.current().files.path(),
        Some(&*root.join("src/alpha.rs"))
    );
}
