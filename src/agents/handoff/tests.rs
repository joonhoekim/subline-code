use super::*;
use crate::testing::*;
use serde_json::{Value, json};

fn agent(id: &str) -> Agent {
    Agent {
        prompt: Prompt::Argument,
        // No program that a test could start.
        command: vec![format!("no-such-program-{id}")],
        ..agent_named(id)
    }
}

fn record(dir: &Path, all: &[Value]) -> PathBuf {
    let path = dir.join("projects/x/0b1c2d3e-0000-4000-8000-000000000001.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: String = all.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(&path, text).unwrap();
    path
}

fn asks(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": text}})
}

fn says(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
}

fn window(brief: &str) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let agents = vec![agent("claude"), agent("codex"), agent("third")];
    let dialog = Handoff::with(&app.current().tree, Kind::Claude, agents, brief);
    app.overlay.open(dialog);
    (dir, app)
}

fn dialog(app: &App) -> &Handoff {
    app.overlay.get().unwrap()
}

#[test]
fn a_brief_names_the_goal_the_state_the_files_and_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work tree");
    let call = json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": "t", "name": "Write", "input": {}}]}});
    let result = json!({"type": "user",
        "toolUseResult": {"type": "create", "filePath": root.join("a.rs"), "content": "x\ny\n"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]}});
    let long = "word ".repeat(5000);
    let all = [
        asks("Build the thing"),
        says("Begun"),
        call,
        result,
        asks("Now test it"),
        says(&long),
    ];
    let path = record(&root, &all);
    let brief = draft(&path, Kind::Claude, Some("/other"), &root).unwrap();
    for part in [
        "work that Claude Code started",
        "## Goal\n\nBuild the thing\n",
        "Last request:\n\nNow test it\n",
        "… (shortened)",
        "- a.rs (+2 −0)\n",
        "## Open points\n\n- \n",
        "It worked in /other,",
    ] {
        assert!(brief.contains(part), "{part}\n{brief}");
    }
    assert!(!brief.contains("Begun") && brief.len() < 10_000);
    // The path is one word for a shell.
    let quoted = crate::shell::quote(path.to_str().unwrap());
    assert!(
        quoted.starts_with('\'') && brief.contains(&format!("`slc conversations read {quoted}`"))
    );
    // One request is not told twice.
    let path = record(&root, &[asks("Only this")]);
    let brief = draft(&path, Kind::Claude, None, &root).unwrap();
    assert_eq!(brief.matches("Only this").count(), 1);
    assert!(brief.contains("- none with an edit tool") && !brief.contains("It worked in"));
    assert!(draft(&root.join("gone"), Kind::Claude, None, &root).is_err());
}

#[test]
fn another_agent_is_offered_first_and_the_edited_brief_starts_it() {
    let (_dir, mut app) = window("Goal\n\n- ");
    assert_eq!(dialog(&app).agents[dialog(&app).index].id, "codex");
    key(&mut app, Key::Tab);
    key(&mut app, Key::Tab);
    assert_eq!(dialog(&app).index, 0);
    key(&mut app, Key::BackTab);
    assert_eq!(dialog(&app).index, 2);
    // Enter belongs to the text.
    key(&mut app, Key::Enter);
    app.handle(Event::Paste("one\r\ntwo\u{1b}".into())).unwrap();
    assert_eq!(dialog(&app).brief.lines()[1..3], ["one", "twoGoal"]);
    assert!(app.starting.is_none());
    let start = crossterm::event::KeyEvent::new(Key::Char('s'), Mod::CONTROL);
    app.handle(Event::Key(start)).unwrap();
    assert!(!app.overlay.is_open() && app.starting.is_some());
}

#[test]
fn a_changed_brief_is_discarded_only_on_a_second_press() {
    let (_dir, mut app) = window("Goal");
    key(&mut app, Key::Char('x'));
    key(&mut app, Key::Esc);
    assert!(app.overlay.is_open());
    assert!(
        screen(&mut app, 100, 30)
            .join("\n")
            .contains("Esc again discards")
    );
    key(&mut app, Key::Char('y'));
    key(&mut app, Key::Esc);
    assert!(app.overlay.is_open());
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open());
    let (_dir, mut app) = window("Goal");
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is_open());
}

#[test]
fn every_button_can_be_clicked_at_each_size() {
    for (width, height) in [(44, 10), (60, 14), (120, 40)] {
        let (_dir, mut app) = window("Goal");
        draw(&mut app, width, height);
        for action in [Action::Choice(1), Action::Submit, Action::Cancel] {
            let screen = app.layout.screen;
            assert!(
                visible(&app, screen, action),
                "{action:?} at {width}x{height}"
            );
        }
        click(&mut app, Action::Choice(2));
        assert_eq!(dialog(&app).index, 2);
        assert!(screen(&mut app, width, height).join("\n").contains("Goal"));
    }
}

#[test]
fn an_empty_brief_or_no_agent_starts_nothing() {
    let (dir, mut app) = window("");
    let start = crossterm::event::KeyEvent::new(Key::Char('s'), Mod::CONTROL);
    app.handle(Event::Key(start)).unwrap();
    assert!(app.starting.is_none());
    assert_eq!(dialog(&app).message.as_deref(), Some("The brief is empty"));
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let dialog = Handoff::with(&app.current().tree, Kind::Claude, vec![], "Goal");
    app.overlay.open(dialog);
    app.handle(Event::Key(start)).unwrap();
    assert!(app.starting.is_none() && app.overlay.is_open());
}

#[test]
fn a_brief_holds_nothing_that_the_user_cannot_see() {
    let hidden = "a\u{202e}b\u{200b}c\u{e0041}d\u{1b}e";
    let (_dir, mut app) = window(hidden);
    assert_eq!(dialog(&app).brief.lines(), ["abcde"]);
    app.handle(Event::Paste(hidden.into())).unwrap();
    assert_eq!(dialog(&app).brief.lines(), ["abcdeabcde"]);
    // Joined signs keep their shape.
    let (_dir, app) = window("\u{1f469}\u{200d}\u{1f4bb} 한국어");
    assert_eq!(
        dialog(&app).brief.lines(),
        ["\u{1f469}\u{200d}\u{1f4bb} 한국어"]
    );
}

#[test]
fn the_other_agent_starts_as_the_user_set_it_and_says_when_it_asks_nothing() {
    let (dir, mut app) = window("The brief");
    let stores = crate::project_settings::Stores::at(dir.path());
    let project = app.current().tree.project.clone();
    let everywhere = crate::project_settings::Place::Everywhere;
    let skip = |o: &mut Options| o.set("permissions", Some(vec!["skip".into()]));
    stores
        .change_agent(&project, everywhere, "codex", skip)
        .unwrap();
    app.overlay.get_mut::<Handoff>().unwrap().settings = Some(stores.load(&project));
    for (width, height) in [(44, 10), (100, 30)] {
        let text = screen(&mut app, width, height).join("\n");
        assert!(text.contains(NEVER), "{text}");
    }
    key(&mut app, Key::Tab);
    let text = screen(&mut app, 100, 30).join("\n");
    assert!(!text.contains(NEVER), "{text}");
}

fn wait(app: &mut App) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while app.overlay.has(|o| o.waits()) {
        assert!(std::time::Instant::now() < end);
        app.tick();
        thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// The dialog for a failed commit, with settings under the same folder.
fn about(agents: Vec<Agent>, sessions: Vec<Session>) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let project = app.current().tree.project.clone();
    let stores = crate::project_settings::Stores::at(dir.path());
    let skip = |o: &mut Options| o.set("permissions", Some(vec!["skip".into()]));
    let everywhere = crate::project_settings::Place::Everywhere;
    stores
        .change_agent(&project, everywhere, "claude", skip)
        .unwrap();
    app.overlay.open(Handoff::about(Order {
        work: Work::Commit,
        root: dir.path().into(),
        project,
        stores,
        agents,
        sessions,
        facts: Box::new(|| Ok("> the facts".into())),
        issue: None,
    }));
    wait(&mut app);
    (dir, app)
}

#[test]
fn work_from_a_page_shows_whole_and_starts_an_agent_that_asks() {
    let (_dir, mut app) = about(vec![agent("claude")], vec![]);
    let text = dialog(&app).brief.lines().join("\n");
    assert!(text.starts_with(Work::Commit.built_in().trim()) && text.ends_with("> the facts"));
    let shown = screen(&mut app, 100, 30).join("\n");
    assert!(shown.contains("It asks permission this time") && !shown.contains(NEVER));
    let options = dialog(&app).options(&agent("claude"));
    assert!(!options.skips(&agent("claude")));
    let start = crossterm::event::KeyEvent::new(Key::Char('s'), Mod::CONTROL);
    app.handle(Event::Key(start)).unwrap();
    assert!(app.starting.is_some());
}

#[test]
fn an_agent_whose_command_never_asks_does_not_get_what_others_wrote() {
    let mut skips = agent("claude");
    skips.command.push("--dangerously-skip-permissions".into());
    let (_dir, mut app) = about(vec![skips.clone()], vec![]);
    let start = crossterm::event::KeyEvent::new(Key::Char('s'), Mod::CONTROL);
    app.handle(Event::Key(start)).unwrap();
    assert!(app.starting.is_none());
    let message = dialog(&app).message.clone().unwrap();
    assert!(message.contains("never asks permission"), "{message}");
    // The same holds for one that runs already.
    let agents = [agent("claude")];
    let words = |w: &str| w.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert!(never_asks(Some("claude"), &agents, skips.command));
    assert!(never_asks(
        Some("codex"),
        &agents,
        words("node /x/codex --yolo")
    ));
    assert!(!never_asks(
        Some("claude"),
        &agents,
        words("claude --model x")
    ));
}

#[test]
fn an_agent_behind_a_script_counts_with_its_own_arguments() {
    let words = |w: &str| w.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let never = |program: &str, commands: &[&str]| {
        let commands = commands.iter().map(|c| words(c)).collect();
        let found = started(program, commands);
        let any = |w: Vec<String>| never_asks(Some(program), &[], w);
        (found.len(), found.into_iter().any(any))
    };
    let skip = "claude --dangerously-skip-permissions";
    assert_eq!(
        never("claude", &["/bin/sh /home/me/claude", skip]),
        (1, true)
    );
    assert_eq!(
        never("claude", &["/bin/sh /home/me/claude", "claude -c"]),
        (1, false)
    );
    // Nothing is known of a script alone.
    assert_eq!(never("claude", &["bash /home/me/claude"]), (0, false));
    assert_eq!(
        never("codex", &["node /x/codex.js", "/v/codex --yolo"]),
        (2, true)
    );
    // A server that it started has arguments of its own.
    assert_eq!(
        never("gemini", &["gemini", "npx -y some-server"]),
        (1, false)
    );
}

#[test]
fn an_agent_that_slc_cannot_tell_to_ask_is_named_as_such() {
    let (_dir, mut app) = about(vec![agent("claude"), agent("mine")], vec![]);
    let shown = |app: &mut App| screen(app, 100, 30).join("\n");
    assert!(!shown(&mut app).contains("Its own settings decide"));
    key(&mut app, Key::Tab);
    assert!(shown(&mut app).contains("Its own settings decide"));
}

#[test]
fn an_agent_that_runs_here_is_a_target_after_those_that_can_start() {
    let root = Path::new("/nowhere");
    let (_dir, mut app) = about(vec![agent("claude")], vec![session_row(5, None, root)]);
    key(&mut app, Key::Tab);
    let shown = screen(&mut app, 100, 30).join("\n");
    assert!(
        shown.contains("▸ job-5") && shown.contains("Send"),
        "{shown}"
    );
    assert_eq!(dialog(&app).session().map(|s| s.id), Some(5));
    key(&mut app, Key::Tab);
    assert!(dialog(&app).session().is_none());
}
