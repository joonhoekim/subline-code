//! The page for one project's settings. It writes only the user's own file.
//! Files are read and written on a thread, starting once the page is polled,
//! so that a page opened for the time after an editor shows the new contents.
use super::{KEYS, Kind, Problem, SHARED, Settings, Source, Stores, Value};
use crate::keys::{lists, project_settings as keys};
use crate::{
    Action, App, editor,
    overlay::{Flow, Overlay},
    sessions::clean,
    ui::{self, Layout},
    widgets::{Ask, Edit, Refused, TextField},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::Frame;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

/// Buttons come first among the positions of `Action::Choice`, rows after.
pub const FILE: usize = 0;
pub const APPROVE: usize = 1;
pub const RESET: usize = 2;
pub const ROWS: usize = 3;

pub struct Row {
    /// A key, `env.NAME`, or empty for a new variable.
    pub name: String,
    pub label: String,
    pub kind: Kind,
    pub value: String,
    pub source: Source,
    pub waits: bool,
    pub description: &'static str,
}

fn rows(settings: &Settings) -> Vec<Row> {
    let mut rows = vec![];
    for key in KEYS {
        let waits = settings.unapproved(key.name).is_some();
        if key.kind != Kind::Table {
            let (value, source) = settings.value(key.name);
            rows.push(Row {
                name: key.name.into(),
                label: key.label.into(),
                kind: key.kind,
                value: value.map_or_else(|| key.default.into(), Value::display),
                source,
                waits,
                description: key.description,
            });
            continue;
        }
        for (name, (value, source)) in settings.variables() {
            rows.push(Row {
                label: format!("${name}"),
                name: format!("env.{name}"),
                kind: Kind::Text,
                value,
                source,
                waits: waits && source == Source::Shared,
                description: key.description,
            });
        }
        rows.push(Row {
            name: String::new(),
            label: "Add variable".into(),
            kind: Kind::Text,
            value: String::new(),
            source: Source::Default,
            waits: false,
            description: "Type NAME=value. New sessions in this project get it.",
        });
    }
    rows
}

enum Done {
    Loaded(Box<Settings>),
    File(PathBuf),
}

pub struct Page {
    pub project: PathBuf,
    stores: Stores,
    settings: Option<Settings>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub edit: Option<TextField>,
    pub error: Option<String>,
    started: bool,
    work: Option<mpsc::Receiver<Result<Done, String>>>,
}

impl Page {
    pub fn new(project: &Path, stores: Stores) -> Self {
        Self {
            project: project.to_owned(),
            stores,
            settings: None,
            rows: vec![],
            selected: 0,
            edit: None,
            error: None,
            started: false,
            work: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.work.is_some() || !self.started
    }

    pub fn problem(&self) -> Option<&Problem> {
        self.settings.as_ref()?.problems.first()
    }

    pub fn row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    fn work(&mut self, run: impl FnOnce(&Stores, &Path) -> Result<Done, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let (stores, project) = (self.stores.clone(), self.project.clone());
        thread::spawn(move || {
            let _ = tx.send(run(&stores, &project));
        });
        self.work = Some(rx);
    }

    fn change(&mut self, name: String, value: Option<Value>) {
        self.work(move |stores, project| {
            stores.change(project, false, &name, value)?;
            Ok(Done::Loaded(Box::new(stores.load(project))))
        });
    }

    fn start_edit(&mut self) {
        self.error = None;
        let Some(row) = self.row() else { return };
        match row.kind {
            Kind::Switch => {
                let value = Value::Switch(row.value != "true");
                self.change(row.name.clone(), Some(value));
            }
            _ if row.value.contains(['\n', '\t']) => {
                self.error = Some("It has several lines. Edit the file with e".into());
            }
            // The default is a word for a person, except for these two.
            Kind::Text | Kind::Command | Kind::List if row.source == Source::Default => {
                self.edit = Some(TextField::default());
            }
            _ => self.edit = Some(row.value.as_str().into()),
        }
    }

    fn save(&mut self) {
        let (Some(row), Some(edit)) = (self.rows.get(self.selected), &self.edit) else {
            return;
        };
        let text = edit.trim();
        let (name, value) = if row.name.is_empty() {
            let Some((name, value)) = text.split_once('=') else {
                self.error = Some("Type NAME=value".into());
                return;
            };
            let value = Value::Text(value.to_owned());
            (format!("env.{}", name.trim()), Ok(value))
        } else if row.kind == Kind::List {
            let items = text.split(',').map(|s| s.trim().to_owned());
            let items = items.filter(|s| !s.is_empty()).collect();
            (row.name.clone(), Ok(Value::List(items)))
        } else {
            (row.name.clone(), Value::parse(row.kind, &[text.to_owned()]))
        };
        match value {
            Ok(value) => self.change(name, Some(value)),
            Err(e) => self.error = Some(e),
        }
    }

    fn edited(&mut self, result: Result<Edit, Refused>) {
        self.error = match result {
            Ok(_) => None,
            Err(_) => Some("Use a single line of up to 4096 bytes".into()),
        };
    }

    fn step(&mut self, delta: isize) {
        let last = self.rows.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
        self.error = None;
    }

    fn choose(&mut self, position: usize) -> Flow {
        match position {
            FILE => self.work(|stores, project| stores.start_private(project).map(Done::File)),
            RESET => {
                if let Some(row) = self.row()
                    && row.source == Source::Private
                {
                    self.change(row.name.clone(), None);
                }
            }
            APPROVE => return self.approve(),
            _ => {
                let row = position - ROWS;
                if row < self.rows.len() {
                    let again = self.selected == row;
                    self.selected = row;
                    self.error = None;
                    if again {
                        self.start_edit();
                    }
                }
            }
        }
        Flow::Stay
    }

    fn approve(&mut self) -> Flow {
        let (Some(row), Some(settings)) = (self.row(), &self.settings) else {
            return Flow::Stay;
        };
        let key = if row.name.starts_with("env.") {
            "env"
        } else {
            &row.name
        };
        // Variables of the user's own say nothing about the repository's.
        let Some(text) = settings.unapproved(key).filter(|_| row.waits) else {
            return Flow::Stay;
        };
        let (project, stores) = (self.project.clone(), self.stores.clone());
        let (key, selected) = (key.to_owned(), self.selected);
        let title = format!("Approve {key} from {SHARED}?");
        Flow::then(move |app| {
            let lines = text.lines().map(str::to_owned).collect();
            let note = "Asked again only when the text changes.";
            let choices = vec![('a', "Approve")];
            app.overlay
                .open(Ask::new(title, note, lines, choices, move |app, choice| {
                    let mut page = Self::new(&project, stores);
                    page.selected = selected;
                    if choice.is_some() {
                        page.started = true;
                        page.work(move |stores, project| {
                            stores.approve(project, &key, &text)?;
                            Ok(Done::Loaded(Box::new(stores.load(project))))
                        });
                    }
                    app.overlay.open(page);
                    Ok(true)
                }));
            Ok(true)
        })
    }
}

impl Overlay for Page {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        ui::project_settings::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let closes = match &event {
            Event::Key(k) => {
                k.code == Key::Esc
                    || k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL)
            }
            Event::Mouse(m) => {
                m.kind == MouseEventKind::Down(MouseButton::Left)
                    && app.layout.hit((m.column, m.row).into()) == Some(Action::Cancel)
            }
            _ => false,
        };
        if closes {
            if self.edit.take().is_some() {
                self.error = None;
                return Ok(Flow::Stay);
            }
            return Ok(Flow::Close);
        }
        if self.busy() {
            return Ok(Flow::Stay);
        }
        match event {
            Event::Paste(text) => {
                if let Some(edit) = &mut self.edit {
                    let result = edit.insert(&text).map(|()| Edit::Changed);
                    self.edited(result);
                }
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if let Some(edit) = &mut self.edit {
                    if k.code == Key::Enter {
                        self.save();
                    } else {
                        let result = edit.key(&k);
                        self.edited(result);
                    }
                    return Ok(Flow::Stay);
                }
                match k.code {
                    Key::Up => self.step(-1),
                    Key::Down => self.step(1),
                    _ if lists::UP.pressed(&k) => self.step(-1),
                    _ if lists::DOWN.pressed(&k) => self.step(1),
                    Key::PageUp => self.step(-5),
                    Key::PageDown => self.step(5),
                    Key::Enter => self.start_edit(),
                    _ if keys::RESET.pressed(&k) => return Ok(self.choose(RESET)),
                    _ if keys::APPROVE.pressed(&k) => return Ok(self.choose(APPROVE)),
                    _ if keys::FILE.pressed(&k) => return Ok(self.choose(FILE)),
                    _ => {}
                }
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp if self.edit.is_none() => self.step(-1),
                MouseEventKind::ScrollDown if self.edit.is_none() => self.step(1),
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Submit) if self.edit.is_some() => self.save(),
                        Some(Action::Submit) => self.start_edit(),
                        Some(Action::Choice(i)) if self.edit.is_none() => {
                            return Ok(self.choose(i));
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if !self.started {
            self.started = true;
            self.work(|stores, project| Ok(Done::Loaded(Box::new(stores.load(project)))));
        }
        let result = match self.work.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("Could not read the settings".into()),
        };
        self.work = None;
        match result {
            Ok(Done::Loaded(settings)) => {
                self.rows = rows(&settings);
                self.settings = Some(*settings);
                self.selected = self.selected.min(self.rows.len() - 1);
                self.edit = None;
                self.error = None;
            }
            Ok(Done::File(path)) => {
                let mut page = Self::new(&self.project, self.stores.clone());
                page.selected = self.selected;
                return Some(Flow::then(move |app| {
                    app.edit = Some(editor::Request {
                        root: path.parent().unwrap_or(&path).to_owned(),
                        path,
                        top: 0,
                        wrap: true,
                    });
                    app.overlay.open(page);
                    Ok(true)
                }));
            }
            Err(e) => self.error = Some(clean(&e.replace('\n', " "))),
        }
        Some(Flow::Stay)
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{App, Duration, Instant, draw, fs, git, key, screen};
    use std::os::unix::fs::PermissionsExt;

    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.overlay.get::<Page>().is_some_and(Page::busy) {
            assert!(Instant::now() < deadline, "timed out");
            app.tick();
            thread::sleep(Duration::from_millis(2));
        }
        draw(app, 120, 24);
    }

    fn page(app: &App) -> &Page {
        app.overlay.get().unwrap()
    }

    fn go(app: &mut App, name: &str) {
        for _ in 0..30 {
            key(app, Key::Up);
        }
        while page(app).row().unwrap().name != name {
            key(app, Key::Down);
        }
    }

    #[test]
    fn values_are_edited_reset_and_approved_in_the_users_own_files() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        let shared = "base = \"dev\"\nsetup = \"make\\nmake test\"\n";
        fs::write(repo.join(SHARED), shared).unwrap();
        let stores = Stores::at(&base);
        let mut app = App::new(vec![repo.clone()]).unwrap();
        app.stores = stores.clone();
        draw(&mut app, 120, 24);
        key(&mut app, Key::Char('P'));
        settle(&mut app);
        assert_eq!(page(&app).row().unwrap().value, "dev");

        key(&mut app, Key::Enter);
        for _ in 0..3 {
            key(&mut app, Key::Backspace);
        }
        app.handle(Event::Paste("main".into())).unwrap();
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(page(&app).row().unwrap().source, Source::Private);
        assert_eq!(stores.load(&repo).base(), Some("main"));
        key(&mut app, Key::Delete);
        settle(&mut app);
        assert_eq!(stores.load(&repo).base(), Some("dev"));

        go(&mut app, "copy");
        key(&mut app, Key::Enter);
        app.handle(Event::Paste(".env, a b".into())).unwrap();
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(stores.load(&repo).copy(), [".env", "a b"]);
        go(&mut app, "wait_for_setup");
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert!(!stores.load(&repo).waits());

        go(&mut app, "");
        key(&mut app, Key::Enter);
        app.handle(Event::Paste("nonsense".into())).unwrap();
        key(&mut app, Key::Enter);
        assert!(page(&app).error.as_ref().unwrap().contains("NAME=value"));
        app.handle(Event::Paste("=1".into())).unwrap();
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(stores.load(&repo).environment(), [b"nonsense=1"]);

        go(&mut app, "setup");
        key(&mut app, Key::Char('a'));
        draw(&mut app, 120, 24);
        let ask = app.overlay.get::<Ask>().unwrap();
        assert_eq!(ask.text, ["make", "make test"]);
        key(&mut app, Key::Enter);
        assert!(app.overlay.is::<Ask>());
        assert!(stores.load(&repo).unapproved("setup").is_some());
        key(&mut app, Key::Char('a'));
        settle(&mut app);
        assert_eq!(stores.load(&repo).unapproved("setup"), None);
        // The repository's file is as it was.
        assert_eq!(fs::read_to_string(repo.join(SHARED)).unwrap(), shared);

        key(&mut app, Key::Char('e'));
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.edit.is_none() {
            assert!(Instant::now() < deadline);
            app.tick();
        }
        let path = app.edit.take().unwrap().path;
        assert_eq!(path, stores.private(&repo).unwrap());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        // The page behind the editor reads the file afterwards.
        fs::write(&path, "base = 3\ncopy_limit_mb = 5\n").unwrap();
        settle(&mut app);
        assert!(page(&app).problem().unwrap().to_string().contains(":1"));
        assert_eq!(stores.load(&repo).copy_limit(), 5 << 20);
        for (w, h) in [(44, 10), (60, 14)] {
            draw(&mut app, w, h);
            go(&mut app, "");
        }
        key(&mut app, Key::Esc);
        assert!(!app.overlay.is_open());
    }

    #[test]
    fn names_and_values_stay_apart_in_the_smallest_window() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().canonicalize().unwrap();
        git(&repo, &["init", "-b", "main"]);
        let shared = "[env]\nAN_UNUSUALLY_LONG_VARIABLE = \"value\"\n";
        fs::write(repo.join(SHARED), shared).unwrap();
        let mut app = App::new(vec![repo.clone()]).unwrap();
        app.stores = Stores::at(&repo);
        app.overlay.open(Page::new(&repo, app.stores.clone()));
        settle(&mut app);
        let text = screen(&mut app, 44, 24).join("\n");
        for key in KEYS.iter().filter(|key| key.name != "env") {
            let whole = format!(" {} ", key.label);
            assert!(text.contains(&whole), "{whole}\n{text}");
        }
        assert!(text.contains("$AN_UNUSUALLY_LO… value"), "{text}");
    }
}
