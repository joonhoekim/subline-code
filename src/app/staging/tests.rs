use crate::{
    app::staging::Target,
    changes::{Kind, act::Verb},
    sync::Updates,
    testing::*,
};
use std::path::PathBuf;

struct Window {
    _temp: tempfile::TempDir,
    root: PathBuf,
    app: App,
    updates: Updates,
}

/// Files are committed first and then edited. Untracked ones start with "new".
fn window(names: &[&str]) -> Window {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for old in [true, false] {
        for name in names.iter().filter(|n| !old || !n.contains("new")) {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, if old { "old\n" } else { "edited\n" }).unwrap();
        }
        if old {
            git(&root, &["add", "-A"]);
            git(
                &root,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "base",
                ],
            );
        }
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    let mut window = Window {
        _temp: temp,
        root,
        app,
        updates: Updates::start(),
    };
    window.wait(|app| !app.current().changes.items.is_empty());
    window
}

impl Window {
    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        wait_until(&mut self.app, &mut self.updates, done);
    }

    fn settle(&mut self) {
        self.wait(|app| !app.staging.busy() && !app.current().changes_requested);
    }

    fn paths(&self, kind: Kind) -> Vec<String> {
        let items = self.app.current().changes.items.iter();
        items
            .filter(|c| c.key.kind == kind)
            .map(|c| c.key.path.to_string_lossy().into_owned())
            .collect()
    }

    fn selected(&self) -> String {
        let w = self.app.current();
        w.changes.items[w.change].key.path.to_string_lossy().into()
    }

    fn shift(&mut self, code: Key) {
        let event = KeyEvent::new(code, KeyModifiers::SHIFT);
        self.app.handle(Event::Key(event)).unwrap();
    }

    fn shows(&mut self, text: &str) -> bool {
        let lines = screen(&mut self.app, 120, 24);
        lines.iter().any(|l| l.contains(text))
    }
}

fn run(verb: Verb, target: Target) -> Action {
    Action::Staging(StagingAction::Run(verb, target))
}

#[test]
fn rows_folders_and_sections_have_a_button_and_the_selection_moves_on() {
    let mut w = window(&["a", "b", "src/one", "src/two"]);
    // The first line is the section.
    click(&mut w.app, run(Verb::Stage, Target::Line(1)));
    w.settle();
    assert_eq!(w.paths(Kind::Staged), ["a"]);
    assert_eq!(w.selected(), "b");
    assert!(w.app.current().tabs.is_empty());
    click(&mut w.app, Action::Changes(ChangeAction::Tree(true)));
    let rows = w.app.current().change_rows();
    let folder =
        |r: &crate::changes::view::Row| matches!(r.node, crate::changes::view::Node::Directory(_));
    let line = rows.lines.iter().position(folder).unwrap();
    click(&mut w.app, run(Verb::Stage, Target::Line(line)));
    w.settle();
    assert_eq!(w.paths(Kind::Staged), ["a", "src/one", "src/two"]);
    assert_eq!(w.paths(Kind::Changes), ["b"]);
    let section = w.app.current().change_rows().lines.iter();
    let section = section
        .enumerate()
        .filter(|(_, r)| r.parent.is_none())
        .nth(1)
        .unwrap()
        .0;
    click(&mut w.app, run(Verb::Unstage, Target::Line(section)));
    w.settle();
    assert_eq!(w.paths(Kind::Changes).len(), 4);
    assert!(w.paths(Kind::Staged).is_empty());
}

#[test]
fn several_files_are_marked_by_key_or_pointer_and_staged_together() {
    let mut w = window(&["a", "b", "c", "d", "e"]);
    w.shift(Key::Down);
    w.shift(Key::Down);
    assert!(w.shows("Stage 3"));
    key(&mut w.app, Key::Esc);
    assert!(w.app.marks().is_empty() && w.app.focus_right);
    let at = |w: &Window, i| {
        let mut all = w.app.layout.right.positions();
        let hit = Some(Action::View(ViewAction::Open(i)));
        all.find(|p| w.app.layout.hit(*p) == hit).unwrap()
    };
    for (i, modifiers) in [(1, KeyModifiers::ALT), (4, KeyModifiers::CONTROL)] {
        let p = at(&w, i);
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: p.x,
            row: p.y,
            modifiers,
        };
        w.app.handle(Event::Mouse(mouse)).unwrap();
    }
    assert!(w.app.current().tabs.is_empty(), "marking opens no diff");
    // The list changes underneath. Marks and the selection follow the paths.
    fs::write(w.root.join("0-new"), "new").unwrap();
    fs::write(w.root.join("b"), "old\n").unwrap();
    w.app.current_mut().changes_requested = true;
    w.settle();
    assert_eq!(w.selected(), "e");
    assert_eq!(w.app.marks().len(), 1);
    key(&mut w.app, Key::Up);
    key(&mut w.app, Key::Char('V'));
    key(&mut w.app, Key::Char('S'));
    w.settle();
    assert_eq!(w.paths(Kind::Staged), ["d", "e"]);
    // A file that is edited again later starts without a mark.
    fs::write(w.root.join("d"), "again").unwrap();
    w.app.current_mut().changes_requested = true;
    w.settle();
    assert!(w.paths(Kind::Changes).contains(&"d".into()) && w.app.marks().is_empty());
}

#[test]
fn discarding_names_the_files_and_waits_for_the_answer() {
    let mut w = window(&["edit", "new", "stay"]);
    let menu = (w.app.layout.right.positions())
        .find(|p| w.app.layout.hit(*p) == Some(run(Verb::Stage, Target::Line(0))))
        .unwrap();
    let heading = (menu.x - 6, menu.y);
    pointer_event(
        &mut w.app,
        heading,
        MouseEventKind::Down(MouseButton::Right),
    );
    let item = rendered_point(&mut w.app, "Discard 3 files…", 120, 24);
    pointer_event(&mut w.app, item, MouseEventKind::Down(MouseButton::Left));
    for text in [
        "Discard changes in 3 files?",
        "lost for good",
        "edited  edit",
        "new  new",
    ] {
        assert!(w.shows(text), "{text}");
    }
    key(&mut w.app, Key::Esc);
    assert_eq!(fs::read(w.root.join("edit")).unwrap(), b"edited\n");
    // D asks about the whole worktree, wherever the focus is.
    let removal = w.app.handle(Event::Key(Key::Char('D').into()));
    assert!(removal.unwrap_err().contains("main checkout"));
    key(&mut w.app, Key::Char('X'));
    assert!(w.shows("Discard changes in 1 file?"));
    key(&mut w.app, Key::Enter);
    w.settle();
    assert_eq!(fs::read(w.root.join("edit")).unwrap(), b"old\n");
    assert!(w.root.join("new").exists());
    assert_eq!(w.paths(Kind::Changes), ["stay", "new"]);
}

#[test]
fn a_busy_repository_offers_a_retry_in_the_panel_at_any_size() {
    let mut w = window(&["file", "other"]);
    let lock = w.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    key(&mut w.app, Key::Char('S'));
    assert!(w.shows("Staging 1 file"));
    w.wait(|app| !app.staging.busy());
    assert!(w.shows("Another Git command"));
    let retry = Action::Staging(StagingAction::Retry);
    draw(&mut w.app, 44, 10);
    assert!(visible(&w.app, w.app.layout.right, retry));
    assert!(visible(
        &w.app,
        w.app.layout.right,
        Action::View(ViewAction::Open(0))
    ));
    fs::remove_file(&lock).unwrap();
    draw(&mut w.app, 120, 24);
    click(&mut w.app, retry);
    w.settle();
    assert_eq!(w.paths(Kind::Staged), ["file"]);
    assert!(!w.shows("Another Git command"));
}

#[test]
fn a_question_opens_at_once_or_waits_in_the_panel_while_a_terminal_has_the_keys() {
    let mut w = window(&["file"]);
    git(&w.root, &["checkout", "-q", "-b", "side"]);
    git(&w.root, &["commit", "-aq", "--no-gpg-sign", "-m", "side"]);
    git(&w.root, &["checkout", "-q", "main"]);
    fs::write(w.root.join("file"), "main\n").unwrap();
    git(&w.root, &["commit", "-aq", "--no-gpg-sign", "-m", "main"]);
    let merge = crate::changes::repo::command(&w.root)
        .args(["merge", "side"])
        .output();
    assert!(!merge.unwrap().status.success());
    w.app.current_mut().changes_requested = true;
    w.settle();
    assert_eq!(w.paths(Kind::Conflicts), ["file"]);
    key(&mut w.app, Key::Char('S'));
    w.app.attached = true;
    w.wait(|app| !app.staging.busy());
    assert!(!w.app.overlay.is_open());
    assert!(w.shows("Conflict markers remain"));
    w.app.attached = false;
    click(&mut w.app, Action::Staging(StagingAction::Review));
    assert!(w.shows("Stage with conflict markers?"));
    key(&mut w.app, Key::Esc);
    assert_eq!(w.paths(Kind::Conflicts), ["file"]);
    key(&mut w.app, Key::Char('S'));
    w.wait(|app| app.overlay.is_open());
    key(&mut w.app, Key::Enter);
    w.settle();
    assert_eq!(w.paths(Kind::Staged), ["file"]);
}
