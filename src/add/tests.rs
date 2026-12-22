use crate::testing::*;

#[test]
fn project_plus_adds_and_reveals_a_tree_without_losing_other_tabs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let other = root.join("other");
    let repo = root.join("demo");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("readme"), "notes").unwrap();
    git(&root, &["init", "-b", "main", "demo"]);
    git(
        &repo,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"],
    );
    let mut app = App::new(vec![other.clone(), repo.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::Projects(ProjectAction::Fold(1)));
    click(&mut app, Action::Worktrees(WorktreeAction::Add(1)));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    assert_eq!(
        app.overlay
            .get::<crate::add::Form>()
            .unwrap()
            .request
            .source
            .root,
        repo
    );
    let dest = root.join("demo-feature-panes");
    assert_eq!(
        app.overlay
            .get::<crate::add::Form>()
            .unwrap()
            .request
            .target(&crate::project_settings::Stores::at(&root).load(&repo)),
        dest
    );
    click(&mut app, Action::Submit);
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    assert!(!app.overlay.is::<crate::add::Form>());
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, dest);
    assert!(app.collapsed.is_empty());
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert_eq!(
        app.current().files.path(),
        Some(other.join("readme").as_path())
    );
    click(&mut app, Action::Worktrees(WorktreeAction::Add(1)));
    click(&mut app, Action::Existing(true));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    key(&mut app, Key::Enter);
    assert_eq!(app.current().tree.root, dest);
    assert!(!app.overlay.is::<crate::add::Form>());
}

#[test]
fn invalid_base_preserves_the_form_and_escape_never_creates_a_tree() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().canonicalize().unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(
        &repo,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"],
    );
    let mut app = App::new(vec![repo.clone()]).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('w'));
    app.handle(Event::Paste("feature/東京".into())).unwrap();
    key(&mut app, Key::Backspace);
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("missing".into())).unwrap();
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("local".into())).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    let form = app.overlay.get::<crate::add::Form>().unwrap();
    assert!(form.error.as_ref().unwrap().contains("missing"));
    assert_eq!(form.request.branch, "feature/東");
    assert_eq!(form.request.path, "local");
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::add::Form>());
    assert!(!repo.join("local").exists());
}
