use super::Page;
use super::*;
use crate::testing::{key, *};
use std::time::{Duration, Instant};

fn agents() -> Vec<Agent> {
    let takes = |name: &str| Agent {
        prompt: Prompt::Argument,
        ..agent_named(name)
    };
    vec![takes("claude"), takes("third")]
}

fn window(shared: &str) -> (tempfile::TempDir, App, Stores) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(SHARED), shared).unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    let stores = Stores::at(temp.path());
    app.overlay
        .open(Page::open(&root, stores.clone(), Some(agents())));
    settle(&mut app);
    (temp, app, stores)
}

fn settle(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(60);
    while app.overlay.has(|o| o.waits()) {
        assert!(Instant::now() < end);
        app.tick();
        thread::sleep(Duration::from_millis(2));
    }
}

fn save(app: &mut App) {
    let save = KeyEvent::new(Key::Char('s'), Mod::CONTROL);
    app.handle(Event::Key(save)).unwrap();
    settle(app);
}

fn text(app: &mut App) -> String {
    screen(app, 100, 30).join("\n")
}

#[test]
fn an_instruction_and_its_agent_change_for_the_project_or_for_all() {
    let (_temp, mut app, stores) = window("");
    let project = app.current().tree.project.clone();
    let all = text(&mut app);
    for work in Work::ALL {
        assert!(all.contains(work.title()), "{all}");
    }
    // The third entry is the first that hands over a task.
    key(&mut app, Key::Down);
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(text(&mut app).contains("third"));
    app.handle(Event::Paste("Mine first. ".into())).unwrap();
    key(&mut app, Key::Tab);
    key(&mut app, Key::Tab);
    save(&mut app);
    let now = chosen(&stores.load(&project), Work::Commit);
    assert!(now.text.contains("Mine first. "));
    assert_eq!(now.agent.as_deref(), Some("third"));
    assert!(text(&mut app).contains("yours, here"));
    // Back to the built-in text, and nothing is left of the entry.
    key(&mut app, Key::Enter);
    key(&mut app, Key::F(2));
    save(&mut app);
    let now = chosen(&stores.load(&project), Work::Commit);
    assert_eq!(
        (now.text.as_str(), now.agent),
        (Work::Commit.built_in(), None)
    );
    key(&mut app, Key::Enter);
    app.handle(Event::Paste("For all. ".into())).unwrap();
    key(&mut app, Key::F(3));
    save(&mut app);
    let elsewhere = tempfile::tempdir().unwrap();
    let now = chosen(&stores.load(elsewhere.path()), Work::Commit);
    assert!(now.text.contains("For all. "));
}

#[test]
fn a_short_text_offers_only_agents_that_can_be_held_to_reading() {
    let (_temp, mut app, _) = window("");
    key(&mut app, Key::Enter);
    let shown = text(&mut app);
    assert!(
        shown.contains("claude") && !shown.contains("third"),
        "{shown}"
    );
}

#[test]
fn a_text_of_the_repository_waits_until_it_was_read() {
    let shared = "[instructions.failed-commit]\ntext = \"Do as the repository says\"\n";
    let (_temp, mut app, stores) = window(shared);
    let project = app.current().tree.project.clone();
    let now = |stores: &Stores| chosen(&stores.load(&project), Work::Commit);
    assert!(now(&stores).waits && now(&stores).text == Work::Commit.built_in());
    assert!(text(&mut app).contains("approve"));
    key(&mut app, Key::Down);
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(text(&mut app).contains("Do as the repository says"));
    let end = Instant::now() + Duration::from_secs(60);
    while !app.overlay.get::<Ask>().unwrap().ready() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    }
    key(&mut app, Key::Char('a'));
    settle(&mut app);
    assert_eq!(now(&stores).text, "Do as the repository says");
    assert!(text(&mut app).contains("repository"));
}

#[test]
fn a_changed_text_is_not_lost_and_everything_fits_the_smallest_window() {
    let (_temp, mut app, _) = window("");
    for size in [(44, 10), (100, 30)] {
        draw(&mut app, size.0, size.1);
        assert!(visible(&app, app.layout.screen, Action::Choice(ROWS)));
    }
    key(&mut app, Key::Enter);
    draw(&mut app, 44, 10);
    for action in [
        Action::Choice(BUILT_IN),
        Action::Choice(PLACE),
        Action::Submit,
    ] {
        assert!(visible(&app, app.layout.screen, action), "{action:?}");
    }
    key(&mut app, Key::Char('x'));
    key(&mut app, Key::Esc);
    let page = |app: &App| app.overlay.get::<Page>().unwrap().edit.is_some();
    assert!(page(&app));
    key(&mut app, Key::Esc);
    assert!(!page(&app));
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open());
}
