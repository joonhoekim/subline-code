use super::*;
use crate::{changes::repo, sync::Updates, testing::*};
use std::os::unix::fs::PermissionsExt;

struct Window {
    app: App,
    updates: Updates,
    root: PathBuf,
    store: PathBuf,
    _temp: tempfile::TempDir,
}

fn repository(root: &Path) {
    fs::create_dir_all(root).unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(root, &["config", key, value]);
    }
}

fn window() -> Window {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    repository(&root);
    open(temp, root, base.join("state"))
}

fn open(temp: tempfile::TempDir, root: PathBuf, store: PathBuf) -> Window {
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.commits.store = Some(store.clone());
    draw(&mut app, 120, 24);
    Window {
        app,
        updates: Updates::start(),
        root,
        store,
        _temp: temp,
    }
}

impl Window {
    fn stage(&self, name: &str, text: &str) {
        fs::write(self.root.join(name), text).unwrap();
        git(&self.root, &["add", "--", name]);
    }

    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        wait_until(&mut self.app, &mut self.updates, done);
    }

    fn ready(&mut self) {
        let root = self.root.clone();
        self.app.commits.refresh();
        self.wait(|app| {
            let desk = app.commits.desk(&root);
            app.commits.asked == app.commits.answered && desk.is_some_and(|d| d.shown.is_some())
        });
    }

    fn open(&mut self) {
        key(&mut self.app, Key::Char('c'));
        draw(&mut self.app, 120, 24);
        self.ready();
    }

    fn desk(&self) -> &Desk {
        self.app.commits.desk(&self.root).unwrap()
    }

    fn message(&self) -> String {
        Desk::written(self.desk().text())
    }

    fn write(&mut self, text: &str) {
        self.app.handle(Event::Paste(text.into())).unwrap();
    }

    fn control(&mut self, c: char) -> Result<bool, String> {
        let event = KeyEvent::new(Key::Char(c), KeyModifiers::CONTROL);
        self.app.handle(Event::Key(event))
    }

    fn finish(&mut self) {
        self.wait(|app| !app.commits.running());
    }

    fn git(&self, args: &[&str]) -> String {
        repo::line(&self.root, args).unwrap_or_default()
    }

    fn hook(&self, script: &str) {
        let path = self.root.join(".git/hooks/pre-commit");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn shows(&mut self, text: &str) -> bool {
        let lines = screen(&mut self.app, 120, 24);
        lines.iter().any(|l| l.contains(text))
    }
}

fn alt(app: &mut App, c: char) {
    let event = KeyEvent::new(Key::Char(c), KeyModifiers::ALT);
    app.handle(Event::Key(event)).unwrap();
}

fn act(action: CommitAction) -> Action {
    Action::Commit(action)
}

#[test]
fn a_message_of_several_lines_is_typed_and_committed_with_its_hash_shown() {
    let mut w = window();
    w.stage("file", "text");
    w.open();
    assert!(w.shows("main · 1 file staged") && w.shows("A file"));
    // Letters that are commands elsewhere are text here.
    for c in "q c".chars() {
        key(&mut w.app, Key::Char(c));
    }
    key(&mut w.app, Key::Enter);
    key(&mut w.app, Key::Enter);
    w.write("본문\r\nend\x1b");
    assert_eq!(w.message(), "q c\n\n본문\nend");
    assert!(w.shows("3/72"));
    w.control('s').unwrap();
    w.finish();
    let short = w.git(&["rev-parse", "--short", "HEAD"]);
    assert!(w.shows(&format!("✓ Committed {short} q c")));
    assert_eq!(w.message(), "");
    w.ready();
    assert!(w.shows("0 files staged"));
    // Esc gives the keys back, also after another tab was shown.
    key(&mut w.app, Key::Esc);
    assert!(!w.app.is_writing());
    key(&mut w.app, Key::Enter);
    assert!(w.app.is_writing());
    key(&mut w.app, Key::Tab);
    key(&mut w.app, Key::Tab);
    assert!(!w.app.is_writing());
}

#[test]
fn a_commit_needs_a_message_and_staged_files() {
    let mut w = window();
    w.open();
    assert!(w.control('s').unwrap_err().contains("Nothing is staged"));
    w.stage("file", "text");
    w.ready();
    assert!(w.control('s').unwrap_err().contains("Write a message"));
    let amend = w.app.act(act(CommitAction::Amend(0)));
    assert!(amend.unwrap_err().contains("no commit to amend"));
}

#[test]
fn an_index_that_changed_since_it_was_shown_is_reported_before_committing() {
    let mut w = window();
    w.stage("mine", "text");
    w.open();
    w.write("message");
    w.stage("agent", "text");
    w.control('s').unwrap();
    w.finish();
    assert!(w.shows("added agent") && w.shows("Nothing was committed"));
    assert_eq!(w.git(&["rev-parse", "HEAD^{commit}"]), "");
    assert_eq!(w.message(), "message");
    w.control('s').unwrap();
    w.finish();
    assert_eq!(w.git(&["ls-tree", "--name-only", "HEAD"]), "agent\nmine");
}

#[test]
fn hook_output_is_live_stays_after_a_failure_and_fits_a_small_window() {
    let mut w = window();
    w.stage("file", "text");
    w.hook("echo first; while [ ! -e go ]; do sleep 0.02; done; seq 1 60; exit 3");
    w.open();
    w.write("message");
    w.control('s').unwrap();
    let root = w.root.clone();
    w.wait(|app| app.commits.desk(&root).unwrap().output == ["first"]);
    assert!(w.shows("Committing…") && w.shows("Cancel commit"));
    // Closing the window would end the hook, so it asks.
    key(&mut w.app, Key::Esc);
    key(&mut w.app, Key::Char('q'));
    assert!(w.shows("Stop the commit and quit?"));
    key(&mut w.app, Key::Esc);
    fs::write(w.root.join("go"), "").unwrap();
    w.finish();
    for size in [(120, 24), (44, 10)] {
        let lines = screen(&mut w.app, size.0, size.1).join("\n");
        assert!(
            lines.contains("status 1") && lines.contains("60"),
            "{lines}"
        );
    }
    draw(&mut w.app, 120, 24);
    let body = w.app.layout.body;
    for _ in 0..30 {
        let at = (body.x + 2, body.bottom() - 2);
        pointer_event(&mut w.app, at, MouseEventKind::ScrollUp);
    }
    assert!(w.shows("first"));
    assert_eq!(w.message(), "message");
    alt(&mut w.app, 'x');
    assert!(w.desk().output.is_empty() && w.shows("A file"));
}

#[test]
fn a_running_commit_is_cancelled_by_its_button() {
    let mut w = window();
    w.stage("file", "text");
    w.hook("touch started; sleep 300");
    w.open();
    w.write("message");
    w.control('s').unwrap();
    let started = w.root.join("started");
    w.wait(|_| started.exists());
    w.write("ignored");
    click(&mut w.app, act(CommitAction::Stop(0)));
    w.finish();
    assert!(w.shows("Stopped. Nothing was committed."));
    assert_eq!(w.message(), "message");
}

#[test]
fn an_amend_shows_the_old_message_warns_about_a_published_commit_and_keeps_the_draft() {
    let mut w = window();
    w.stage("file", "text");
    git(&w.root, &["commit", "-q", "-m", "old subject"]);
    git(&w.root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    w.open();
    w.write("next");
    click(&mut w.app, act(CommitAction::Amend(0)));
    assert_eq!(w.message(), "old subject");
    assert!(w.control('s').unwrap_err().contains("Reading"));
    w.ready();
    assert!(w.shows("already on origin/main"));
    w.write(" fixed");
    w.control('s').unwrap();
    assert!(w.shows("Replace this commit?") && w.shows("old subject"));
    key(&mut w.app, Key::Enter);
    w.finish();
    assert_eq!(w.git(&["log", "--format=%s"]), "old subject fixed");
    assert_eq!(w.message(), "next");
    // Another program commits while an amend is prepared.
    w.ready();
    alt(&mut w.app, 'a');
    w.ready();
    git(&w.root, &["commit", "-q", "--allow-empty", "-m", "agent"]);
    w.control('s').unwrap();
    key(&mut w.app, Key::Enter);
    w.finish();
    assert_eq!(w.message(), "next");
    assert!(w.shows("Amend is off"));
}

#[test]
fn a_draft_belongs_to_its_worktree_and_survives_a_restart() {
    let mut w = window();
    w.stage("file", "text");
    git(&w.root, &["commit", "-q", "-m", "one"]);
    w.open();
    w.write("half a thought");
    let store = w.store.clone();
    let root = w.root.clone();
    let saved = |dir: &Path| drafts::load(dir, &root).unwrap();
    w.wait(|_| saved(&store).is_some());
    click(&mut w.app, act(CommitAction::Amend(0)));
    w.write(" more");
    // Closing saves what the last second added.
    let Window { app, _temp, .. } = w;
    drop(app);
    let mut w = open(_temp, root.clone(), store.clone());
    w.open();
    assert_eq!(w.message(), "one more");
    click(&mut w.app, act(CommitAction::Amend(0)));
    assert_eq!(w.message(), "half a thought");
    w.stage("file", "more");
    w.ready();
    w.control('s').unwrap();
    w.finish();
    w.wait(|_| saved(&store).is_none());
}

#[test]
fn a_repository_of_a_folder_has_its_own_tab_and_a_click_places_the_cursor() {
    let mut w = window();
    let folder = w.root.with_file_name("space");
    for name in ["alpha", "beta"] {
        repository(&folder.join(name));
        fs::write(folder.join(name).join("file"), name).unwrap();
    }
    git(&folder.join("beta"), &["add", "file"]);
    let mut app = App::new(vec![folder.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    wait_until(&mut app, &mut w.updates, |app| {
        !app.current().changes_requested
    });
    app.act(act(CommitAction::Open(Some(1)))).unwrap();
    draw(&mut app, 120, 24);
    assert_eq!(app.current().page(), Some(&Page::Commit("beta".into())));
    let root = folder.join("beta");
    wait_until(&mut app, &mut w.updates, |app| {
        app.commits.desk(&root).unwrap().shown.is_some()
    });
    app.handle(Event::Paste("한글 ab\nsecond".into())).unwrap();
    draw(&mut app, 120, 24);
    let area = app.commits.desk(&root).unwrap().area.get();
    let at = (area.x + 4, area.y);
    pointer_event(&mut app, at, MouseEventKind::Down(MouseButton::Left));
    key(&mut app, Key::Char('!'));
    let text = Desk::written(app.commits.desk(&root).unwrap().text());
    assert_eq!(text, "한글! ab\nsecond");
    app.act(act(CommitAction::Commit(0))).unwrap();
    wait_until(&mut app, &mut w.updates, |app| !app.commits.running());
    let subject = repo::line(&root, &["log", "--format=%s"]);
    assert_eq!(subject.as_deref(), Some("한글! ab second"));
}

#[test]
fn typing_before_the_old_draft_is_read_does_not_replace_it() {
    let w = window();
    let old = Draft::new(&w.root, "old".into(), None);
    drafts::save(&w.store, vec![old]).unwrap();
    let Window {
        mut app,
        _temp,
        root,
        store,
        ..
    } = w;
    key(&mut app, Key::Char('c'));
    draw(&mut app, 120, 24);
    app.handle(Event::Paste("new".into())).unwrap();
    assert_eq!(app.commits.unsaved().count(), 0);
    // The window closes before the background reader answers.
    drop(app);
    let draft = drafts::load(&store, &root).unwrap().unwrap();
    assert_eq!(draft.message, "old\nnew");
}

#[test]
fn a_worktree_stays_while_a_commit_runs_in_it() {
    let mut w = window();
    w.stage("file", "text");
    git(&w.root, &["commit", "-q", "-m", "base"]);
    let topic = w.root.with_file_name("topic");
    let path = topic.to_str().unwrap();
    git(&w.root, &["worktree", "add", "-q", "-b", "topic", path]);
    fs::write(topic.join("new"), "text").unwrap();
    git(&topic, &["add", "new"]);
    w.hook("touch started; while [ ! -e go ]; do sleep 0.02; done");
    let mut app = App::new(vec![w.root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    app.switch(1).unwrap();
    w.app = app;
    w.root = topic.clone();
    w.open();
    w.write("message");
    w.control('s').unwrap();
    w.wait(|_| topic.join("started").exists());
    let remove = Action::Worktrees(WorktreeAction::Remove(1));
    let refused = w.app.act(remove).unwrap_err();
    assert!(refused.contains("commit runs"), "{refused}");
    fs::write(topic.join("go"), "").unwrap();
    w.finish();
    w.app.act(remove).unwrap();
    assert!(w.app.overlay.is_open());
}

fn hand(w: &mut Window, action: HandAction) {
    draw(&mut w.app, 120, 24);
    click(&mut w.app, Action::Hand(action));
}

#[test]
fn a_draft_replaces_the_message_after_a_yes_and_can_be_taken_back() {
    let mut w = window();
    let base = w.root.parent().unwrap().to_owned();
    w.app.stores = crate::project_settings::Stores::at(&base);
    w.open();
    assert!(!w.shows("Draft"), "nothing is staged");
    w.stage("file", "text");
    w.ready();
    assert!(!w.shows("Draft"), "no agent can write one");
    w.app.hands.agents = vec![agent_script(
        &base,
        "claude",
        "cat > /dev/null; echo Add 파일",
    )];
    w.write("mine");
    hand(&mut w, HandAction::DraftMessage(0));
    let root = w.root.clone();
    let runs = move |app: &App| app.commits.desk(&root).unwrap().drafting.runs();
    let idle = |app: &App| !runs(app);
    w.wait(idle);
    assert_eq!(w.message(), "mine");
    assert!(w.shows("claude gets changes") && w.shows("Yes, draft"));
    hand(&mut w, HandAction::DraftMessage(0));
    w.wait(idle);
    assert_eq!(w.message(), "Add 파일");
    assert!(w.shows("Draft from claude"));
    assert_eq!(
        w.git(&["rev-list", "--all", "--count"]),
        "0",
        "nothing is committed"
    );
    assert!(w.shows("Undo draft"));
    hand(&mut w, HandAction::DraftMessage(0));
    assert_eq!(w.message(), "mine");
    assert!(!w.shows("Draft from claude"));
}

/// The consent is only one when all of it can be read.
#[test]
fn whoever_gets_the_code_is_named_in_full_in_a_small_window() {
    let mut w = window();
    let base = w.root.parent().unwrap().to_owned();
    w.app.stores = crate::project_settings::Stores::at(&base);
    w.stage("file", "text");
    w.open();
    w.ready();
    let mut agent = agent_script(&base, "claude", "cat > /dev/null; echo x");
    agent.name = "Claude Code".into();
    w.app.hands.agents = vec![agent];
    hand(&mut w, HandAction::DraftMessage(0));
    let root = w.root.clone();
    w.wait(move |app| !app.commits.desk(&root).unwrap().drafting.runs());
    for size in [(120, 36), (80, 24), (44, 10)] {
        let text = screen(&mut w.app, size.0, size.1).join(" ");
        let text = text.replace('│', " ");
        let words: Vec<_> = text.split_whitespace().collect();
        let text = words.join(" ");
        for part in [
            "Claude Code gets",
            "Other secrets go along.",
            "for this project.",
        ] {
            assert!(text.contains(part), "{part} at {size:?}\n{text}");
        }
        assert!(text.contains("Yes, draft"), "{text}");
    }
}

#[test]
fn a_refused_commit_is_handed_over_with_its_output_and_a_stopped_one_is_not() {
    let mut w = window();
    w.app.stores = crate::project_settings::Stores::at(w.root.parent().unwrap());
    w.app.hands.agents = vec![crate::agents::catalog::Agent {
        prompt: crate::agents::catalog::Prompt::Argument,
        ..agent_named("no-such-agent")
    }];
    w.stage("file", "text");
    w.hook("echo 'lint: file is wrong'; exit 3");
    w.open();
    assert!(!w.shows("Hand to an agent"));
    w.write("message");
    w.control('s').unwrap();
    w.finish();
    hand(&mut w, HandAction::Commit(0));
    w.wait(|app| !app.overlay.has(|o| o.waits()));
    let text = screen(&mut w.app, 120, 60).join("\n");
    assert!(
        text.contains("> lint: file is wrong") && text.contains("`git commit`"),
        "{text}"
    );
    key(&mut w.app, Key::Esc);
    w.hook("touch started; sleep 300");
    w.control('s').unwrap();
    let started = w.root.join("started");
    w.wait(|_| started.exists());
    draw(&mut w.app, 120, 24);
    click(&mut w.app, act(CommitAction::Stop(0)));
    w.finish();
    assert!(!w.shows("Hand to an agent"));
}
