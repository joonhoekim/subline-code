use super::*;
use crate::testing::*;

fn agent(id: &str, prompt: Prompt) -> Agent {
    Agent {
        id: id.into(),
        name: format!("Agent {id}"),
        command: vec![id.into()],
        prompt,
        resume: vec![],
    }
}

fn window(root: &Path) -> App {
    let mut app = App::new(vec![root.into()]).unwrap();
    let agents = vec![agent("one", Prompt::Argument), agent("two", Prompt::None)];
    let launcher = Launcher::with(&app.current().tree, agents);
    app.overlay.open(launcher);
    app
}

fn message(app: &App) -> Option<&str> {
    app.overlay.get::<Launcher>()?.message.as_deref()
}

#[test]
fn a_prompt_needs_an_agent_that_takes_one() {
    let root = tempfile::tempdir().unwrap();
    let mut app = window(root.path());
    app.handle(Event::Paste("fix\r\nit".into())).unwrap();
    key(&mut app, Key::Enter);
    assert!(message(&app).unwrap().contains("shell takes no prompt"));
    assert!(app.starting.is_none());
    key(&mut app, Key::Down);
    assert_eq!(app.overlay.get::<Launcher>().unwrap().text(), "fix\nit");
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(message(&app).unwrap().contains("Agent two takes no prompt"));
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open() && app.starting.is_none());
}

#[test]
fn every_row_and_button_can_be_clicked_at_each_size() {
    let root = tempfile::tempdir().unwrap();
    for (width, height) in [(44, 10), (60, 14), (120, 24)] {
        let mut app = window(root.path());
        draw(&mut app, width, height);
        for action in [
            Action::Choice(1),
            Action::Choice(2),
            Action::Submit,
            Action::Cancel,
        ] {
            let screen = app.layout.screen;
            assert!(
                visible(&app, screen, action),
                "{action:?} at {width}x{height}"
            );
        }
        let two = app
            .layout
            .targets
            .iter()
            .find(|t| t.1 == Action::Choice(2))
            .unwrap()
            .0;
        pointer_event(
            &mut app,
            (two.x, two.y),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert_eq!(
            app.overlay.get::<Launcher>().unwrap().agent().unwrap().id,
            "two"
        );
    }
}

#[test]
fn the_last_choice_of_a_project_is_selected_unless_the_user_was_faster() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    remember_in(&state, &project, "one").unwrap();
    remember_in(&state, &project, "two").unwrap();
    remember_in(&state, &root.path().join("gone"), "one").unwrap();
    remember_in(&state, &project, "shell").unwrap();
    remember_in(&state, &project, "two").unwrap();
    let choices = read_choices(&state).unwrap();
    assert_eq!(
        choices.values().collect::<Vec<_>>(),
        ["two"],
        "folders that are gone are dropped"
    );

    let app = App::new(vec![project.clone()]).unwrap();
    let found = || Found {
        agents: vec![agent("one", Prompt::None), agent("two", Prompt::None)],
        last: Some("two".into()),
        settings: None,
        problem: None,
    };
    let mut launcher = Launcher::with(&app.current().tree, vec![]);
    launcher.found(found());
    assert_eq!(launcher.agent().unwrap().id, "two");
    let mut launcher = Launcher::with(&app.current().tree, vec![agent("one", Prompt::None)]);
    launcher.list.select(1);
    launcher.found(found());
    assert_eq!(launcher.agent().unwrap().id, "one");
}

#[test]
fn a_program_that_ends_at_once_leaves_its_command_in_the_status_line() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.start_session("one --resume 'a b'".into(), || Ok(7));
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.pending.is_none() {
        assert!(Instant::now() < deadline);
        app.poll_start();
    }
    app.end_sessions(&[7].into());
    assert!(app.pending.is_none());
    assert!(app.error.as_deref().unwrap().contains("one --resume 'a b'"));
}

#[test]
fn options_chosen_once_start_the_agent_and_stay_when_asked() {
    let root = tempfile::tempdir().unwrap();
    let mut app = window(root.path());
    let stores = Stores::at(root.path());
    let launcher = app.overlay.get_mut::<Launcher>().unwrap();
    launcher.agents = vec![agent_named("claude")];
    launcher.stores = stores.clone();
    key(&mut app, Key::Tab);
    assert!(message(&app).unwrap().contains("shell has no options"));
    key(&mut app, Key::Down);
    for (width, height) in [(44, 10), (120, 24)] {
        draw(&mut app, width, height);
        let screen = app.layout.screen;
        assert!(visible(&app, screen, Action::Choice(OPTIONS)));
    }
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("opus".into())).unwrap();
    for (width, height) in [(44, 10), (120, 24)] {
        draw(&mut app, width, height);
        let screen = app.layout.screen;
        for action in [Action::Choice(0), Action::Choice(5), Action::Submit] {
            assert!(visible(&app, screen, action), "{action:?} at {width}");
        }
    }
    key(&mut app, Key::Up);
    key(&mut app, Key::Right);
    key(&mut app, Key::Enter);
    let launcher = app.overlay.get::<Launcher>().unwrap();
    let claude = launcher.agent().unwrap();
    assert_eq!(launcher.detail(claude), "claude --model=opus");
    let deadline = Instant::now() + Duration::from_secs(5);
    let project = app.current().tree.project.clone();
    while app.overlay.get::<Launcher>().unwrap().keeping.is_some() {
        assert!(Instant::now() < deadline);
        app.poll_overlay();
    }
    assert_eq!(message(&app), None);
    let kept = stores.load(&project).agent("claude");
    assert_eq!(kept.model.as_deref(), Some("opus"));
}

#[test]
fn no_agent_starts_past_defaults_that_cannot_be_read() {
    let root = tempfile::tempdir().unwrap();
    let mut app = window(root.path());
    let stores = Stores::at(root.path());
    let file = stores.defaults().unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[agents.claude]\npermissions = \"plan").unwrap();
    let project = app.current().tree.project.clone();
    let launcher = app.overlay.get_mut::<Launcher>().unwrap();
    launcher.agents = vec![agent_named("claude")];
    launcher.settings = Some(stores.load(&project));
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert!(message(&app).unwrap().contains("defaults.toml:2"));
    assert!(app.pending.is_none());
}
