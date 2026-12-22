//! What tests of the window share: a window to draw into, keys and clicks,
//! repositories and sessions. A test lives beside the code it is about, in
//! `tests.rs` of that module, and starts with `use crate::testing::*`.
pub(crate) use crate::{
    Action, App, Page, Panel, add,
    app::{
        ChangeAction, FileAction, ProjectAction, SessionAction, StagingAction, TabAction,
        ViewAction, WorktreeAction,
    },
    catalog, context_menu, dock, picker, saved,
    sessions::Session,
    settings, theme, ui, usage, workspace,
};
pub(crate) use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
pub(crate) use ratatui::{Terminal, backend::TestBackend};
pub(crate) use std::{
    fs,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

pub fn draw(app: &mut App, width: u16, height: u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
}

pub fn key(app: &mut App, code: Key) {
    assert!(
        app.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            .unwrap()
    );
}

pub fn click(app: &mut App, target: Action) {
    let p = (0..24)
        .flat_map(|row| (0..120).map(move |column| (column, row)))
        .find(|p| app.layout.hit((*p).into()) == Some(target))
        .expect("visible action");
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(Event::Mouse(MouseEvent {
            kind,
            column: p.0,
            row: p.1,
            modifiers: KeyModifiers::NONE,
        }))
        .unwrap();
    }
    draw(app, 120, 24);
}

pub fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
pub fn hide_workbench_hosts() {
    use crate::sessions::is_workbench;
    assert!(is_workbench("slc-view-123-1", None));
    assert!(is_workbench("shell", Some("/bin/subline-code")));
    assert!(is_workbench("shell", Some("/bin/slc")));
    assert!(!is_workbench("shell", Some("bash")));
}

pub fn wait_for_creation(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while app
        .overlay
        .get::<crate::add::Form>()
        .is_some_and(add::Form::busy)
    {
        assert!(
            Instant::now() < deadline,
            "timed out creating a test worktree"
        );
        app.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(app, 120, 24);
}

pub fn pointer_event(app: &mut App, point: (u16, u16), kind: MouseEventKind) {
    app.handle(Event::Mouse(MouseEvent {
        kind,
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
}

pub fn drag(app: &mut App, start: (u16, u16), end: (u16, u16)) {
    for (p, kind) in [
        (start, MouseEventKind::Down(MouseButton::Left)),
        (end, MouseEventKind::Drag(MouseButton::Left)),
        (end, MouseEventKind::Up(MouseButton::Left)),
    ] {
        pointer_event(app, p, kind);
        draw(app, 120, 24);
    }
}

pub fn tab_at(app: &App, n: usize) -> (u16, u16) {
    app.layout
        .tab_strips
        .iter()
        .flat_map(|(r, _)| r.positions())
        .map(|p| (p.x, p.y))
        .find(|p| app.layout.hit((*p).into()) == Some(Action::Tabs(TabAction::Select(n))))
        .unwrap()
}

/// An agent whose program has its name.
pub fn agent_named(name: &str) -> crate::agents::catalog::Agent {
    crate::agents::catalog::Agent {
        id: name.into(),
        name: name.into(),
        command: vec![name.into()],
        prompt: Default::default(),
        resume: vec![],
    }
}

/// An agent in `dir` that is only this shell script.
pub fn agent_script(dir: &Path, name: &str, script: &str) -> crate::agents::catalog::Agent {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    crate::agents::catalog::Agent {
        command: vec![path.to_str().unwrap().into()],
        prompt: crate::agents::catalog::Prompt::Argument,
        ..agent_named(name)
    }
}

pub fn session_row(id: u64, parent: Option<u64>, root: &Path) -> Session {
    Session {
        id,
        identity: None,
        ports: vec![],
        parent,
        name: format!("job-{id}"),
        agent_program: None,
        away: false,
        agents: vec![],
        title: String::new(),
        dir: Some(root.into()),
        activity: subline_terminal_proto::activity::Display::direct(
            subline_terminal_proto::SessionId(id),
            Some(subline_terminal_proto::activity::State::Working),
        ),
        note: String::new(),
        depth: 0,
        windows: 0,
    }
}

pub fn visible(app: &App, area: ratatui::layout::Rect, action: Action) -> bool {
    area.positions().any(|p| app.layout.hit(p) == Some(action))
}

pub fn tab_fixture(root: &Path) -> App {
    for file in ["first", "second", "third", "z-last"] {
        fs::write(root.join(file), file).unwrap();
    }
    let mut app = App::new(vec![root.into()]).unwrap();
    draw(&mut app, 150, 24);
    for i in 0..4 {
        app.act(Action::View(ViewAction::Open(i))).unwrap();
    }
    draw(&mut app, 150, 24);
    app
}

pub fn select_tab(app: &mut App, i: usize, modifiers: KeyModifiers) {
    let (column, row) = tab_at(app, i);
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(Event::Mouse(MouseEvent {
            column,
            row,
            kind,
            modifiers,
        }))
        .unwrap();
    }
    draw(app, 150, 24);
}

pub fn rendered_point(app: &mut App, label: &str, width: u16, height: u16) -> (u16, u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
    for y in 0..height {
        let line: String = (0..width).map(|x| frame.buffer[(x, y)].symbol()).collect();
        if let Some((before, _)) = line.split_once(label) {
            return (unicode_width::UnicodeWidthStr::width(before) as u16, y);
        }
    }
    panic!("Missing {label}");
}

pub fn pointer_at((column, row): (u16, u16), kind: MouseEventKind) -> Event {
    Event::Mouse(MouseEvent {
        column,
        row,
        kind,
        modifiers: KeyModifiers::NONE,
    })
}

impl App {
    /// The patch in the active tab, read now, or the reason why there is none.
    pub fn patch(&mut self) -> Vec<String> {
        self.current()
            .active
            .map_or(vec![], |tab| self.patch_of(tab))
    }

    pub fn patch_of(&mut self, tab: usize) -> Vec<String> {
        draw(self, 120, 24);
        crate::sync::read_git(self);
        self.shown_patch(tab)
    }

    /// The patch as last read.
    pub fn shown_patch(&self, tab: usize) -> Vec<String> {
        let Some(view) = self.view(tab) else {
            return vec![];
        };
        match view.document() {
            Some(document) => document.patch.text(),
            None => view.error().cloned().into_iter().collect(),
        }
    }
}

/// The window's text, one line per row.
pub fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
    let row = |y| (0..width).map(move |x| (x, y));
    (0..height)
        .map(|y| row(y).map(|p| frame.buffer[p].symbol()).collect())
        .collect()
}

/// Run the window's background work until something holds.
pub fn wait_until(app: &mut App, updates: &mut crate::sync::Updates, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(app) {
        assert!(
            Instant::now() < deadline,
            "timed out: {:?}",
            screen(app, 120, 24)
        );
        app.tick();
        updates.tick(app);
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(
        app,
        app.layout.screen.width.max(44),
        app.layout.screen.height.max(10),
    );
}
