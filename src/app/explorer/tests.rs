use crate::{
    app::explorer::{ExplorerAction, Verb},
    changes::act::Trash,
    context_menu::Menu,
    sync::Updates,
    testing::*,
    widgets::{Confirm, Prompt, TextField},
};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Window {
    _temp: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
    app: App,
    updates: Updates,
}

fn window(files: &[&str]) -> Window {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (root, bin) = (base.join("project"), base.join("bin"));
    fs::create_dir(&root).unwrap();
    fs::create_dir(&bin).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for name in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{name}\n")).unwrap();
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.focus_right = true;
    draw(&mut app, 120, 24);
    let mut window = Window {
        _temp: temp,
        root,
        bin,
        app,
        updates: Updates::start(),
    };
    window.settle();
    window
}

impl Window {
    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        wait_until(&mut self.app, &mut self.updates, done);
    }

    fn wait_for(&mut self, path: &str, listed: bool) {
        let path = self.root.join(path);
        self.wait(|app| app.current().files.lists(&path) == listed);
    }

    fn settle(&mut self) {
        self.wait(|app| app.explorer.progress().is_none() && !app.current().files.unsettled());
    }

    fn explore(&mut self, verb: Verb, path: &str, directory: bool) {
        let mut path = self.root.join(path);
        if path.as_os_str().as_encoded_bytes().ends_with(b"/") {
            path = self.root.clone();
        }
        self.app.explore(verb, &path, directory).unwrap();
    }

    fn answer(&mut self, text: &str) {
        let prompt = self.app.overlay.get_mut::<Prompt>().expect("a prompt");
        prompt.field = TextField::from(text);
        // The event loop shows an error the same way.
        if let Err(error) = self.app.handle(Event::Key(Key::Enter.into())) {
            self.app.error = Some(error);
        }
        self.settle();
    }

    fn lists(&self, path: &str) -> bool {
        self.app.current().files.lists(&self.root.join(path))
    }

    fn open(&mut self, name: &str) {
        let path = self.root.join(name);
        self.app.open_file(&path, None).unwrap();
    }

    fn tabs(&self) -> Vec<PathBuf> {
        let tabs = self.app.current().tabs.iter();
        tabs.filter_map(|t| match &t.page {
            Page::File(path) => Some(path.strip_prefix(&self.root).unwrap().into()),
            _ => None,
        })
        .collect()
    }

    fn selected(&self) -> PathBuf {
        let (path, ..) = self.app.current().files.selected().unwrap();
        path.strip_prefix(&self.root).unwrap().into()
    }

    /// A program in place of the trash.
    fn trash(&mut self, script: &str) {
        let program = self.bin.join("trash");
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        self.app.staging.trash = Some(Trash {
            program,
            args: vec![],
        });
    }
}

#[test]
fn a_new_file_opens_and_its_folders_unfold() {
    let mut w = window(&["a"]);
    w.explore(Verb::NewFile, "", true);
    w.answer("docs/deep/notes.md");
    assert!(w.root.join("docs/deep/notes.md").is_file());
    assert_eq!(w.tabs(), [Path::new("docs/deep/notes.md")]);
    assert_eq!(w.selected(), Path::new("docs/deep/notes.md"));
}

#[test]
fn a_taken_name_keeps_the_dialog_and_what_was_typed() {
    let mut w = window(&["a", "b"]);
    w.explore(Verb::Rename, "a", false);
    w.answer("b");
    assert_eq!(w.app.error.as_deref(), Some("b already exists"));
    let prompt = w.app.overlay.get_mut::<Prompt>().unwrap();
    assert_eq!(prompt.field.to_string(), "b");
    for name in ["a", "b"] {
        let text = fs::read_to_string(w.root.join(name)).unwrap();
        assert_eq!(text, format!("{name}\n"));
    }
    // A name that is no name never reaches the disk.
    w.answer("../out");
    assert!(w.app.overlay.is_open());
    w.answer("c");
    assert!(!w.app.overlay.is_open() && w.root.join("c").is_file());
}

#[test]
fn tabs_and_open_folders_follow_a_rename() {
    let mut w = window(&["src/one", "src/two", "src2/other"]);
    for name in ["src/one", "src/two", "src2/other"] {
        w.open(name);
    }
    w.settle();
    w.explore(Verb::Rename, "src", true);
    w.answer("lib");
    let expected = ["lib/one", "lib/two", "src2/other"].map(PathBuf::from);
    assert_eq!(w.tabs(), expected);
    assert!(w.lists("lib/one") && w.lists("src2/other") && !w.lists("src"));
    assert_eq!(w.selected(), Path::new("lib"));
}

#[test]
fn an_action_keeps_its_path_when_the_rows_move() {
    let mut w = window(&["m-file", "z"]);
    let gone = w.bin.join("gone");
    w.trash(&format!("mv -- \"$1\" '{}'", gone.display()));
    let at = rendered_point(&mut w.app, "m-file", 120, 24);
    pointer_event(&mut w.app, at, MouseEventKind::Down(MouseButton::Right));
    assert!(w.app.overlay.get::<Menu>().is_some());
    // Another program adds files above the row while the menu is open.
    for name in ["b", "c", "d"] {
        fs::write(w.root.join(name), name).unwrap();
    }
    w.wait_for("d", true);
    let point = rendered_point(&mut w.app, "Delete…", 120, 24);
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        pointer_event(&mut w.app, point, kind);
    }
    assert!(w.app.overlay.get::<Confirm>().is_some());
    key(&mut w.app, Key::Enter);
    w.settle();
    assert_eq!(fs::read_to_string(gone).unwrap(), "m-file\n");
    for name in ["b", "c", "d", "z"] {
        assert!(w.root.join(name).exists(), "{name}");
    }
}

#[test]
fn a_deleted_file_closes_its_tab_and_a_refusal_asks_again() {
    let mut w = window(&["a", "b"]);
    w.open("a");
    w.open("b");
    w.trash("echo no room >&2; exit 1");
    w.explore(Verb::Delete, "a", false);
    key(&mut w.app, Key::Enter);
    w.settle();
    assert!(w.root.join("a").exists());
    let again = w.app.overlay.get::<Confirm>().expect("a second question");
    assert!(again.title.contains("for good") && again.note.contains("no room"));
    key(&mut w.app, Key::Enter);
    w.settle();
    assert!(!w.root.join("a").exists());
    assert_eq!(w.tabs(), [Path::new("b")]);
}

#[test]
fn hidden_and_ignored_files_follow_the_menu() {
    let mut w = window(&[".env", "a.log", "target/out", "src/a"]);
    // Rules that change count at once.
    fs::write(w.root.join(".gitignore"), "*.log\n/target\n").unwrap();
    w.wait_for("a.log", false);
    assert!(w.lists(".env") && w.lists("src") && !w.lists("target"));
    w.explore(Verb::ShowHidden, "", true);
    w.wait_for(".env", false);
    assert!(w.lists("src"));
    w.explore(Verb::ShowIgnored, "", true);
    w.wait_for("a.log", true);
    assert!(w.lists("target") && !w.lists(".env"));
}

#[test]
fn a_new_file_that_the_tree_hides_is_named() {
    let mut w = window(&["a"]);
    fs::write(w.root.join(".gitignore"), "*.log\n").unwrap();
    w.explore(Verb::NewFile, "", true);
    w.answer("x.log");
    w.wait(|app| app.error.is_some());
    let error = w.app.error.clone().unwrap();
    assert!(error.starts_with("x.log is hidden or ignored"), "{error}");
}

#[test]
fn the_tree_shows_an_opened_file_once_and_again_when_asked() {
    let mut w = window(&["src/deep/a", "top"]);
    w.open("src/deep/a");
    w.settle();
    assert_eq!(w.selected(), Path::new("src/deep/a"));
    // A folder that the user folds stays folded.
    w.explore(Verb::Toggle, "src", true);
    w.app.load().unwrap();
    w.settle();
    assert!(!w.lists("src/deep"));
    let reveal = Action::Explorer(ExplorerAction::Reveal(0));
    w.app.act(reveal).unwrap();
    w.settle();
    assert_eq!(w.selected(), Path::new("src/deep/a"));
}

#[test]
fn marks_show_the_git_state_beside_names() {
    let mut w = window(&["src/a", "b-file"]);
    git(&w.root, &["add", "b-file"]);
    w.wait(|app| {
        let mark = app.current().marks().get(Path::new("b-file"));
        mark.is_some_and(|mark| mark.status == "A")
    });
    let text = screen(&mut w.app, 120, 24);
    let row = |name: &str| {
        let line = text.iter().rfind(|l| l.contains(name)).unwrap();
        line.trim_end_matches([' ', '│']).to_owned()
    };
    assert!(row("b-file").ends_with('A'), "{text:#?}");
    assert!(row("src").ends_with('•'), "{text:#?}");
}

#[test]
fn a_worktree_in_the_list_is_not_deleted_as_a_folder() {
    let mut w = window(&["a"]);
    let root = w.root.clone();
    let error = w.app.explore(Verb::Delete, &root, true).unwrap_err();
    assert!(error.contains("Workspace"));
}

#[test]
fn a_question_before_deleting_names_what_git_cannot_bring_back() {
    let mut w = window(&["src/a", "lib/inner/file"]);
    w.trash("exit 1");
    git(&w.root.join("lib/inner"), &["init", "-q"]);
    let changed = w.root.join("src/a");
    w.wait(|app| app.current().marks().get(Path::new("src/a")).is_some());
    assert!(changed.exists());
    let mut asked = |path: &str, directory| {
        w.explore(Verb::Delete, path, directory);
        let items = w.app.overlay.get::<Confirm>().unwrap().items.join("|");
        key(&mut w.app, Key::Esc);
        items
    };
    assert!(asked("src/a", false).contains("not committed"));
    assert!(asked("src", true).contains("not committed"));
    assert!(asked("lib", true).contains("Git repository lib/inner"));
    assert!(asked("lib/inner", true).contains("repository of its own"));
}

#[test]
fn a_running_copy_has_a_button_that_ends_it() {
    let mut w = window(&["a/file"]);
    // Large enough to be still running, and without any blocks of its own.
    let big = fs::File::create(w.root.join("a/big")).unwrap();
    big.set_len(1 << 40).unwrap();
    w.explore(Verb::Duplicate, "a", true);
    let prompt = w.app.overlay.get_mut::<Prompt>().unwrap();
    prompt.field = TextField::from("b");
    key(&mut w.app, Key::Enter);
    let shown = screen(&mut w.app, 100, 24).join("\n");
    assert!(shown.contains("Copying…"), "{shown}");
    click(&mut w.app, Action::Explorer(ExplorerAction::Stop));
    w.settle();
    assert_eq!(w.app.error.as_deref(), Some("Stopped. Nothing was copied"));
    assert!(!w.app.overlay.is_open());
    let names = fs::read_dir(&w.root).unwrap().count();
    assert_eq!(names, 2, ".git and a");
}

#[test]
fn a_name_that_was_not_changed_stays_as_it_is() {
    let mut w = window(&["a "]);
    w.explore(Verb::Rename, "a ", false);
    key(&mut w.app, Key::Enter);
    w.settle();
    assert!(w.root.join("a ").exists() && !w.app.overlay.is_open());
}

#[test]
fn the_history_of_a_file_is_reached_from_its_row() {
    let mut w = window(&["src/a", "z"]);
    git(&w.root, &["add", "."]);
    let commit = [
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@b",
        "commit",
        "-qm",
        "first",
    ];
    git(&w.root, &commit);
    w.explore(Verb::History, "src/a", false);
    let page = &w.app.current().tabs.last().unwrap().page;
    assert!(matches!(page, Page::History { .. }), "{page:?}");
}
