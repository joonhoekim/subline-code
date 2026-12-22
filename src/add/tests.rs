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

#[test]
fn a_repositorys_command_and_a_large_copy_wait_for_an_answer() {
    use crate::{project_settings::Stores, widgets::Ask};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let repo = base.join("repo");
    git(&base, &["init", "-b", "main", "repo"]);
    fs::write(repo.join(".gitignore"), "big\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--no-gpg-sign", "-m", "initial"]);
    fs::write(repo.join("big"), "data").unwrap();
    let shared = "setup = \"touch ran\"\ncopy = [\"big\"]\ncopy_limit_mb = 0\n";
    fs::write(repo.join(".slc.toml"), shared).unwrap();
    let mut app = App::new(vec![repo.clone()]).unwrap();
    app.stores = Stores::at(&base);
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('w'));
    app.handle(Event::Paste("topic".into())).unwrap();
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    assert_eq!(app.overlay.get::<Ask>().unwrap().text, ["touch ran"]);
    // Back returns to the form as it was, and nothing exists yet.
    key(&mut app, Key::Esc);
    let form = app.overlay.get::<crate::add::Form>().unwrap();
    assert_eq!(form.request.branch, "topic");
    assert!(!base.join("repo-topic").exists());
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    key(&mut app, Key::Char('s'));
    draw(&mut app, 44, 10);
    assert!(app.overlay.get::<Ask>().unwrap().title.contains("4 B in 1"));
    key(&mut app, Key::Char('c'));
    wait_for_creation(&mut app);
    let tree = base.join("repo-topic");
    assert_eq!(app.current().tree.root, tree);
    assert_eq!(fs::read(tree.join("big")).unwrap(), b"data");
    assert!(!tree.join("ran").exists());
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("Setup command not run")
    );
    assert!(app.stores.load(&repo).unapproved("setup").is_some());
}

#[test]
fn the_form_offers_a_task_only_with_an_agent() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    git(&base, &["init", "-b", "main"]);
    let mut app = App::new(vec![base.clone()]).unwrap();
    let source = app.current().tree.clone();
    let stores = crate::project_settings::Stores::at(&base);
    let mut form = add::Form::new(source, stores);
    form.agents = ["one", "two"]
        .map(|name| crate::agents::catalog::Agent {
            id: name.into(),
            name: name.into(),
            command: vec![name.into()],
            prompt: Default::default(),
            resume: vec![],
        })
        .into();
    app.overlay.open(form);
    for (w, h) in [(44, 10), (60, 12), (120, 24)] {
        draw(&mut app, w, h);
    }
    let form = |app: &App| {
        let form = app.overlay.get::<add::Form>().unwrap();
        (form.field, form.agent)
    };
    for _ in 0..3 {
        key(&mut app, Key::Tab);
    }
    assert_eq!(form(&app), (add::Field::Agent, None));
    key(&mut app, Key::Tab);
    assert_eq!(form(&app).0, add::Field::Branch);
    key(&mut app, Key::BackTab);
    key(&mut app, Key::Right);
    key(&mut app, Key::Right);
    assert_eq!(form(&app).1, Some(1));
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("fix\nthe test\n".into())).unwrap();
    assert_eq!(
        app.overlay.get::<add::Form>().unwrap().prompt,
        "fix the test"
    );
    key(&mut app, Key::BackTab);
    key(&mut app, Key::Right);
    assert_eq!(form(&app).1, None);
}

#[test]
fn a_copy_that_leaves_out_many_files_names_only_some() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let repo = base.join("repo");
    git(&base, &["init", "-b", "main", "repo"]);
    let commit = ["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"];
    git(&repo, &commit);
    fs::write(repo.join(".git/info/exclude"), "links/\n").unwrap();
    fs::create_dir(repo.join("links")).unwrap();
    for i in 0..add::MOST_NOTES + 5 {
        std::os::unix::fs::symlink("/outside", repo.join(format!("links/{i}"))).unwrap();
    }
    let stores = crate::project_settings::Stores::at(&base);
    fs::write(repo.join(".slc.toml"), "copy = [\"links/\"]\n").unwrap();
    let tree = crate::projects::direct(std::slice::from_ref(&repo)).swap_remove(0);
    let mut request = add::Request::new(tree, stores);
    request.branch = "topic".into();
    let created = request.prepare().unwrap().run(&Default::default()).unwrap();
    assert_eq!(created.notes.len(), add::MOST_NOTES + 1);
    assert_eq!(created.notes.last().unwrap(), "Not copied: 5 more");
}
