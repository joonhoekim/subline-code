use crate::testing::*;

#[test]
fn switching_trees_restores_tabs_and_inspectors_by_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let main = base.join("atlas");
    let topic = base.join("topic");
    git(&base, &["init", "-b", "main", "atlas"]);
    fs::write(main.join("file"), "initial\n").unwrap();
    git(&main, &["add", "file"]);
    git(&main, &["commit", "--no-gpg-sign", "-m", "initial"]);
    git(&main, &["worktree", "add", "-b", "feature", "../topic"]);
    fs::write(main.join("file"), "main only\n").unwrap();
    fs::write(topic.join("file"), "topic only\n").unwrap();
    let mut app = App::new(vec![topic.clone(), main.clone()]).unwrap();
    assert_eq!(app.trees.len(), 2);
    assert_eq!(app.selected, 1);
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(app.current().tabs.len(), 2);
    assert!(app.patch().iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert!(app.current().tabs.is_empty());
    assert_eq!(app.current().panel, Panel::Files);
    assert!(app.patch().is_empty());
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(1)));
    assert_eq!(app.current().panel, Panel::Changes);
    assert_eq!(app.current().active, Some(1));
    assert!(app.patch().iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert_eq!(
        app.current().files.path(),
        Some(topic.join("file").as_path())
    );
    click(&mut app, Action::Tabs(TabAction::Select(1)));
    click(&mut app, Action::Tabs(TabAction::CloseActive));
    assert_eq!(app.current().tabs.len(), 1);
    git(&main, &["worktree", "add", "-b", "extra", "../extra"]);
    key(&mut app, Key::Char('r'));
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, topic);
    assert_eq!(app.current().tabs.len(), 1);
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert_eq!(app.current().panel, Panel::Agents);
    assert_eq!(
        app.current().files.path(),
        Some(main.join("file").as_path())
    );
    key(&mut app, Key::Char('3'));
    key(&mut app, Key::Enter);
    assert!(app.patch().iter().any(|s| s == "+main only"));
}

#[test]
fn the_window_removes_a_worktree_only_after_naming_the_loss() {
    use crate::{project_settings::Stores, remove::dialog::Dialog, widgets::Ask};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (main, topic) = (base.join("main"), base.join("topic"));
    git(&base, &["init", "-b", "main", "main"]);
    let commit = ["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"];
    git(&main, &commit);
    git(&main, &["worktree", "add", "-b", "topic", "../topic"]);
    git(
        &topic,
        &[
            "commit",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            "only here",
        ],
    );
    fs::write(topic.join("draft"), "x").unwrap();
    fs::write(main.join(".slc.toml"), "archive = \"touch ../ran\"\n").unwrap();
    let mut app = App::new(vec![main.clone()]).unwrap();
    app.stores = Stores::at(&base);
    let settle = |app: &mut App| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.overlay.is::<Dialog>() {
            assert!(Instant::now() < deadline, "timed out");
            app.tick();
            std::thread::sleep(Duration::from_millis(2));
        }
        draw(app, 120, 24);
    };
    draw(&mut app, 120, 24);
    app.switch(1).unwrap();
    assert_eq!(app.current().tree.root, topic);
    key(&mut app, Key::Char('D'));
    settle(&mut app);
    let ask = app.overlay.get::<Ask>().unwrap();
    assert!(
        ask.text.iter().any(|l| l.contains("draft")),
        "{:?}",
        ask.text
    );
    // Neither Enter nor Esc removes anything.
    key(&mut app, Key::Enter);
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open() && topic.join("draft").exists());

    key(&mut app, Key::Char('D'));
    settle(&mut app);
    key(&mut app, Key::Char('b'));
    // The commits of the branch are named before it goes.
    draw(&mut app, 120, 24);
    let ask = app.overlay.get::<Ask>().unwrap();
    assert!(ask.text[1].contains("only here"), "{:?}", ask.text);
    key(&mut app, Key::Char('d'));
    // The repository's command needs its own answer.
    draw(&mut app, 120, 24);
    assert_eq!(app.overlay.get::<Ask>().unwrap().text, ["touch ../ran"]);
    assert!(!base.join("ran").exists());
    key(&mut app, Key::Char('a'));
    settle(&mut app);
    assert!(!app.overlay.is_open());
    assert!(base.join("ran").exists() && !topic.exists());
    assert_eq!(app.trees.len(), 1);
    assert_eq!(app.current().tree.root, main);
    let press = Event::Key(Key::Char('D').into());
    assert!(app.handle(press).unwrap_err().contains("main checkout"));
}
