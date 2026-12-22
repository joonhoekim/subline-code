use super::{dialog::Dialog, *};
use crate::{project_settings::Stores, testing::*, widgets::Ask};

fn settle(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.overlay.is::<Dialog>() {
        assert!(Instant::now() < deadline, "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    draw(app, 44, 24);
}

#[test]
fn run_setup_names_the_files_of_a_forks_worktree_and_copies_them_after_a_yes() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (main, topic) = (base.join("main"), base.join("topic"));
    git(&base, &["init", "-b", "main", "main"]);
    let commit = ["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"];
    git(&main, &commit);
    git(&main, &["worktree", "add", "-b", "topic", "../topic"]);
    fs::write(main.join(".git/info/exclude"), ".env\n").unwrap();
    fs::write(main.join(".env"), "KEY=1").unwrap();
    fs::write(main.join(".slc.toml"), "copy = [\".env\"]\n").unwrap();
    let mut app = App::new(vec![main.clone()]).unwrap();
    app.stores = Stores::at(&base);
    let settings = app.stores.load(&main);
    mark(&topic, &plan(&main, &settings).unwrap()).unwrap();
    let run = Action::Worktrees(WorktreeAction::Setup(1));

    app.act(run).unwrap();
    settle(&mut app);
    let ask = app.overlay.get::<Ask>().unwrap();
    assert!(ask.title.contains("1 ignored file, 5 B"), "{}", ask.title);
    assert_eq!(ask.text, [".env"]);
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open() && !topic.join(".env").exists());

    app.act(run).unwrap();
    settle(&mut app);
    key(&mut app, Key::Char('c'));
    settle(&mut app);
    assert_eq!(fs::read_to_string(topic.join(".env")).unwrap(), "KEY=1");
    assert_eq!(app.error.as_deref(), Some("Files copied"));
    assert_eq!(source(&topic).unwrap(), None);
}
