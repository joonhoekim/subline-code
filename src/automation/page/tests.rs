use super::*;
use crate::{
    automation::{definition::Changes, runs::Outcome, runs::Runs},
    testing::{App, Terminal, TestBackend, click, draw, git, key},
};

struct Desk {
    app: App,
    store: Store,
    _temp: tempfile::TempDir,
}

impl Desk {
    /// Two automations in a repository: `build` never ran, and `night` ran
    /// once and failed.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        let mut app = App::new(vec![repo.clone()]).unwrap();
        app.stores = Stores::at(&base);
        let store = Store::beside(&app.stores).unwrap();
        for name in ["build", "night"] {
            let changes: Changes = vec![
                ("folder", Some(repo.to_str().unwrap().into())),
                (
                    "command",
                    Some(toml_edit::Array::from_iter(["true"]).into()),
                ),
                ("every", Some("6h".into())),
            ];
            store.create(name, changes, &|_| Ok(())).unwrap();
        }
        let mut desk = Self {
            app,
            store,
            _temp: temp,
        };
        desk.record(Outcome::Failed, "Ended with exit code 2");
        draw(&mut desk.app, 120, 24);
        key(&mut desk.app, Key::Char('J'));
        desk.settle();
        desk
    }

    fn record(&self, outcome: Outcome, note: &str) {
        let dir = self.store.lock("night").unwrap();
        let mut runs: Runs = dir.runs(&self.store).unwrap();
        let now = Timestamp::now();
        runs.add(outcome, None, now).finish(outcome, note);
        dir.save(&self.store, &mut runs).unwrap();
    }

    fn settle(&mut self) {
        let end = Instant::now() + Duration::from_secs(60);
        while self.app.overlay.get::<Page>().is_some_and(Page::busy) {
            assert!(Instant::now() < end, "timed out");
            self.app.tick();
            thread::sleep(Duration::from_millis(2));
        }
        draw(&mut self.app, 120, 24);
    }

    /// The page after everything on the disk was read once more.
    fn fresh(&mut self) -> &mut Page {
        self.app.overlay.get_mut::<Page>().unwrap().read = None;
        self.app.tick();
        self.settle();
        self.app.overlay.get_mut().unwrap()
    }

    fn page(&self) -> &Page {
        self.app.overlay.get().unwrap()
    }

    fn text(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let app = &mut self.app;
        terminal
            .draw(|frame| app.layout = ui::draw(frame, app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rows = buf.content.chunks(width.into());
        let rows = rows.map(|row| row.iter().map(|c| c.symbol()).collect::<String>());
        rows.collect::<Vec<_>>().join("\n")
    }
}

#[test]
fn an_automation_is_turned_off_and_a_failure_is_explained() {
    let mut desk = Desk::new();
    for (width, height) in [(120, 24), (80, 24), (44, 10)] {
        let text = desk.text(width, height);
        assert!(text.contains("build") && text.contains("failed"), "{text}");
        assert!(text.contains("slc auto service install."), "{text}");
    }
    desk.text(120, 24);
    assert_eq!(desk.page().row().unwrap().name, "build");
    key(&mut desk.app, Key::Char(' '));
    desk.settle();
    assert!(!desk.store.load("build").unwrap().enabled);
    desk.fresh();
    assert!(desk.text(120, 24).contains("○ build"));
    draw(&mut desk.app, 120, 24);
    click(&mut desk.app, Action::Choice(SWITCH));
    desk.settle();
    assert!(desk.store.load("build").unwrap().enabled);

    key(&mut desk.app, Key::Down);
    assert!(desk.text(120, 24).contains("Run 1: Ended with exit code 2"));
    assert!(desk.text(44, 10).contains("exit code 2"));
    // Another automation above does not move the selection.
    fs::write(desk.store.path("a"), "x").unwrap();
    let page = desk.fresh();
    assert_eq!(
        (page.selected, page.row().unwrap().name.as_str()),
        (2, "night")
    );
    assert!(desk.text(120, 24).contains("Cannot be read"));
    key(&mut desk.app, Key::Esc);
    assert!(!desk.app.overlay.is_open());
}

#[test]
fn past_runs_are_listed_and_one_shows_its_output() {
    let mut desk = Desk::new();
    fs::write(
        desk.store.run_file("night", 1, "log"),
        "one\nno rule to make\n",
    )
    .unwrap();
    let private = fs::Permissions::from_mode(0o600);
    fs::set_permissions(desk.store.run_file("night", 1, "log"), private).unwrap();
    // The first click chooses, and the second opens.
    click(&mut desk.app, Action::Choice(ROWS + 1));
    assert!(desk.page().past.is_none());
    click(&mut desk.app, Action::Choice(ROWS + 1));
    desk.record(Outcome::Succeeded, "");
    desk.fresh();
    let text = desk.text(120, 24);
    assert!(text.contains("Automations  /  night"), "{text}");
    assert!(text.contains("succeeded") && text.contains("failed"));
    assert!(desk.text(44, 10).contains("succeeded"));
    key(&mut desk.app, Key::Down);
    // A new run does not change which one is chosen.
    desk.record(Outcome::Succeeded, "");
    assert_eq!(desk.fresh().run().unwrap().0.id, 1);
    // Its session is gone.
    key(&mut desk.app, Key::Char('o'));
    assert!(desk.page().error.as_ref().unwrap().contains("gone"));
    key(&mut desk.app, Key::Char('s'));
    assert!(desk.app.overlay.is::<Page>());

    key(&mut desk.app, Key::Enter);
    desk.settle();
    let ask = desk.app.overlay.get::<Ask>().unwrap();
    assert_eq!(ask.text, ["one", "no rule to make"]);
    key(&mut desk.app, Key::Esc);
    desk.settle();
    assert_eq!(desk.page().past, Some(("night".into(), 2)));
    key(&mut desk.app, Key::Esc);
    assert!(desk.page().past.is_none());
}

#[test]
fn a_run_from_the_page_shows_why_it_could_not_start_and_edits_open_the_file() {
    let mut desk = Desk::new();
    // Unit tests have no session service.
    key(&mut desk.app, Key::Char('n'));
    desk.settle();
    let error = desk.page().error.clone().unwrap();
    assert!(error.contains("Could not start a session"), "{error}");
    let runs = desk.store.runs("build").unwrap();
    assert_eq!(runs[0].outcome, Outcome::Failed);

    key(&mut desk.app, Key::Char('e'));
    let edit = desk.app.edit.take().unwrap();
    assert_eq!(edit.path, desk.store.path("build"));
    // An editor that writes a new file.
    fs::set_permissions(&edit.path, fs::Permissions::from_mode(0o644)).unwrap();
    desk.settle();
    assert!(desk.page().row().unwrap().definition.is_ok());
    let mode = edit.path.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_session_of_a_run_opens_in_the_worktree_of_its_folder() {
    let mut desk = Desk::new();
    let folder = desk.app.roots[0].join("inside");
    desk.app.open_run(&folder, 7).unwrap();
    assert!(desk.app.pending_session(7));
    let error = desk.app.open_run(Path::new("/elsewhere"), 7).unwrap_err();
    assert!(error.contains("project list"));
}

#[test]
fn a_run_that_is_still_starting_can_be_stopped() {
    let mut desk = Desk::new();
    let dir = desk.store.lock("night").unwrap();
    let mut runs = dir.runs(&desk.store).unwrap();
    let id = runs.add(Outcome::Starting, None, Timestamp::now()).id;
    let _hold = desk.store.hold("night", id).unwrap();
    dir.save(&desk.store, &mut runs).unwrap();
    drop(dir);
    desk.fresh();
    click(&mut desk.app, Action::Choice(ROWS + 1));
    desk.settle();
    click(&mut desk.app, Action::Choice(STOP));
    let ask = desk.app.overlay.get::<Ask>().unwrap();
    assert!(ask.text[0].contains("still starting"));
    key(&mut desk.app, Key::Char('s'));
    desk.settle();
    let run = desk.store.runs("night").unwrap().pop().unwrap();
    assert_eq!((run.id, run.outcome), (id, Outcome::Stopped));
}

#[test]
fn a_damaged_list_of_runs_is_named_with_its_file() {
    let mut desk = Desk::new();
    let file = desk.store.folder("night").join("runs.json");
    fs::write(&file, "{").unwrap();
    key(&mut desk.app, Key::Down);
    desk.fresh();
    for (width, height) in [(200, 24), (80, 24), (44, 10)] {
        assert!(desk.text(width, height).contains("unreadable"));
    }
    let text = desk.text(200, 24).replace(['\n', '│', ' '], "");
    assert!(text.contains("night/runs.jsonisdamaged"), "{text}");
    draw(&mut desk.app, 120, 24);
    key(&mut desk.app, Key::Enter);
    let text = desk.text(120, 24);
    assert!(text.contains("cannot be read") && !text.contains("No runs yet"));
}

#[test]
fn an_empty_page_says_how_to_begin() {
    let mut desk = Desk::new();
    for name in ["build", "night"] {
        desk.store.remove(name).unwrap();
    }
    desk.fresh();
    for (width, height) in [(120, 24), (44, 10)] {
        assert!(desk.text(width, height).contains("slc auto add"));
    }
    for code in [Key::Enter, Key::Char('n'), Key::Char('o'), Key::Down] {
        key(&mut desk.app, code);
    }
    assert!(desk.page().past.is_none());
}

#[test]
fn an_automation_whose_agent_asks_nothing_says_so() {
    let mut desk = Desk::new();
    let agent: Changes = vec![("command", None), ("agent", Some("claude".into()))];
    let prompt = ("prompt", Some("tidy up".into()));
    let changes = agent.into_iter().chain([prompt]).collect();
    desk.store.change("build", changes, &|_| Ok(())).unwrap();
    let project = desk.app.current().tree.project.clone();
    assert!(!desk.fresh().rows[0].skips);
    let stores = desk.app.stores.clone();
    let everywhere = crate::project_settings::Place::Everywhere;
    let skip =
        |o: &mut crate::agents::options::Options| o.set("permissions", Some(vec!["skip".into()]));
    stores
        .change_agent(&project, everywhere, "claude", skip)
        .unwrap();
    assert!(desk.fresh().rows[0].skips);
    for (width, height) in [(44, 10), (80, 24)] {
        let text = crate::testing::screen(&mut desk.app, width, height).join("\n");
        assert!(text.contains("NEVER ASKS PERMISSION"), "{text}");
    }
}
