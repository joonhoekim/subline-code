//! The page of automations: what runs next, how the last run went, and the
//! runs before it. Everything is read and done on threads, because a check, a
//! worktree or a disk can take a while.
use super::{
    definition::{Definition, Program},
    runner::{self, Claim},
    runs::Run,
    schedule, scheduler,
    store::Store,
    supervise,
};
use crate::keys::{automations as keys, lists};
use crate::{
    Action, App,
    agents::catalog,
    editor,
    overlay::{Flow, Overlay},
    project_settings::Stores,
    sessions::clean,
    ui::{self, Layout},
    widgets::Ask,
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use jiff::Timestamp;
use ratatui::Frame;
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Buttons come first among the positions of `Action::Choice`, rows after.
pub const SWITCH: usize = 0;
pub const RUN: usize = 1;
pub const OPEN: usize = 2;
pub const FILE: usize = 3;
pub const STOP: usize = 4;
pub const ROWS: usize = 5;

const REFRESH: Duration = Duration::from_secs(2);
/// More of a log is for `slc auto logs`.
const LOG_LINES: usize = 500;

/// One automation as it was read last.
pub struct Row {
    pub name: String,
    pub definition: Result<Definition, String>,
    pub next: String,
    /// The newest first, each with its session while that is there.
    pub runs: Vec<(Run, Option<u64>)>,
    /// Why the runs cannot be read.
    pub damaged: Option<String>,
    /// Its agent starts without permission questions.
    pub skips: bool,
}

struct Seen {
    rows: Vec<Row>,
    on: bool,
}

enum Done {
    Seen(Result<Seen, String>),
    /// Something the user asked for is finished.
    Acted(Result<(), String>),
    Log(String, Vec<String>),
}

pub struct Page {
    store: Store,
    stores: Stores,
    projects: Arc<Mutex<Projects>>,
    pub rows: Vec<Row>,
    /// Something starts the automations on time.
    pub on: bool,
    pub loaded: bool,
    pub selected: usize,
    /// The name of the automation whose runs are shown, and the chosen run.
    pub past: Option<(String, usize)>,
    /// The chosen run, for a view that has not read the runs yet.
    kept: Option<u64>,
    pub error: Option<String>,
    done: (Sender<Done>, Receiver<Done>),
    reading: bool,
    acting: usize,
    /// When the last reading began.
    read: Option<Instant>,
    /// A file that an editor may have replaced with one others can read.
    edited: Option<String>,
}

/// The project of each folder. Git tells it, and the page reads every few seconds.
type Projects = HashMap<PathBuf, PathBuf>;

/// Whether the agent of an automation starts without permission questions.
/// Nobody may be there to see what it does.
pub fn skips(d: &Definition, stores: &Stores, projects: &mut Projects) -> bool {
    let Program::Agent(name) = &d.program else {
        return false;
    };
    let folder = d.folder.clone();
    let project = projects
        .entry(folder)
        .or_insert_with_key(|folder| runner::tree(folder).project);
    catalog::find(name).is_ok_and(|a| stores.load(project).agent(&a.id).skips(&a))
}

fn look(store: &Store, stores: &Stores, projects: &mut Projects) -> Result<Seen, String> {
    let now = Timestamp::now();
    let rows = store.list()?.into_iter().map(|(name, definition)| {
        let next = match &definition {
            Ok(d) if d.enabled => store
                .next(d, now)
                .map_or("never".into(), |at| schedule::brief(at, now)),
            _ => String::new(),
        };
        let (runs, damaged) = match store.runs(&name) {
            Ok(runs) => (runs, None),
            Err(e) => (vec![], Some(e)),
        };
        let runs = runs.into_iter().rev();
        let runs = runs.map(|run| {
            let session = store.session(&name, &run);
            (run, session)
        });
        Row {
            runs: runs.collect(),
            damaged,
            skips: definition
                .as_ref()
                .is_ok_and(|d| skips(d, stores, projects)),
            name,
            definition,
            next,
        }
    });
    Ok(Seen {
        rows: rows.collect(),
        on: scheduler::on(store),
    })
}

impl Page {
    pub fn new(store: Store, stores: Stores) -> Self {
        Self {
            store,
            stores,
            projects: Arc::default(),
            rows: vec![],
            on: true,
            loaded: false,
            selected: 0,
            past: None,
            kept: None,
            error: None,
            done: mpsc::channel(),
            reading: false,
            acting: 0,
            read: None,
            edited: None,
        }
    }

    /// The same view, for the time after another dialog.
    fn again(&self) -> Self {
        Self {
            selected: self.selected,
            past: self.past.clone(),
            kept: self.run().map(|(run, _)| run.id).or(self.kept),
            ..Self::new(self.store.clone(), self.stores.clone())
        }
    }

    pub fn row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    /// The run the buttons are about: the chosen one, or the last.
    pub fn run(&self) -> Option<&(Run, Option<u64>)> {
        let i = self.past.as_ref().map_or(0, |(_, i)| *i);
        self.row()?.runs.get(i)
    }

    /// The run that can be ended: one that is still starting, or has a session.
    pub fn stoppable(&self) -> Option<&(Run, Option<u64>)> {
        let there = |(run, session): &&(Run, Option<u64>)| run.outcome.going() || session.is_some();
        match self.past {
            Some(_) => self.run().filter(there),
            None => self.row()?.runs.iter().find(there),
        }
    }

    /// The run whose session can be opened. On the list it is the
    /// newest one with a session: a skipped run may have come after it.
    pub fn open(&self) -> Option<&(Run, Option<u64>)> {
        match self.past {
            Some(_) => self.run().filter(|(_, session)| session.is_some()),
            None => self.row()?.runs.iter().find(|(_, s)| s.is_some()),
        }
    }

    fn read(&mut self) {
        self.reading = true;
        self.read = Some(Instant::now());
        let (store, tx) = (self.store.clone(), self.done.0.clone());
        let (stores, projects) = (self.stores.clone(), self.projects.clone());
        let edited = self.edited.take();
        thread::spawn(move || {
            if let Some(name) = edited {
                let private = fs::Permissions::from_mode(0o600);
                let _ = fs::set_permissions(store.path(&name), private);
            }
            let _ = tx.send(Done::Seen(look(
                &store,
                &stores,
                &mut projects.lock().unwrap(),
            )));
        });
    }

    fn act(&mut self, run: impl FnOnce(&Store, &Stores) -> Result<(), String> + Send + 'static) {
        self.error = None;
        self.acting += 1;
        let (store, stores) = (self.store.clone(), self.stores.clone());
        let tx = self.done.0.clone();
        thread::spawn(move || {
            let _ = tx.send(Done::Acted(run(&store, &stores)));
        });
    }

    fn step(&mut self, delta: isize) {
        let (at, count) = match &self.past {
            Some((_, i)) => (*i, self.row().map_or(0, |r| r.runs.len())),
            None => (self.selected, self.rows.len()),
        };
        let next = at.saturating_add_signed(delta).min(count.saturating_sub(1));
        self.choose_row(next);
    }

    fn choose_row(&mut self, i: usize) {
        self.error = None;
        match &mut self.past {
            Some((_, at)) => *at = i,
            None => self.selected = i,
        }
    }

    /// Enter: the runs of an automation, then what a run printed.
    fn enter(&mut self) {
        let Some(row) = self.row() else { return };
        if self.past.is_none() {
            self.past = Some((row.name.clone(), 0));
            self.error = None;
            return;
        }
        let Some((run, _)) = self.run() else { return };
        let (name, run) = (row.name.clone(), run.clone());
        let (store, tx) = (self.store.clone(), self.done.0.clone());
        self.acting += 1;
        thread::spawn(move || {
            let title = format!("{name} · run {}", run.id);
            let done = match supervise::output(&store, &name, &run) {
                Ok(output) => {
                    let output = output.unwrap_or_default();
                    let lines: Vec<_> = output.lines().map(clean).collect();
                    let from = lines.len().saturating_sub(LOG_LINES);
                    let lines = match lines.is_empty() {
                        true => vec!["Nothing was kept of its output".into()],
                        false => lines[from..].to_vec(),
                    };
                    Done::Log(title, lines)
                }
                Err(e) => Done::Acted(Err(e)),
            };
            let _ = tx.send(done);
        });
    }

    fn choose(&mut self, position: usize) -> Flow {
        let Some(row) = self.rows.get(self.selected) else {
            return Flow::Stay;
        };
        let name = row.name.clone();
        match position {
            SWITCH if self.past.is_none() => {
                if let Ok(d) = &row.definition {
                    let on = !d.enabled;
                    self.act(move |store, _| store.switch(&name, on, Timestamp::now()).map(|_| ()));
                }
            }
            RUN => self.act(move |store, stores| {
                let d = store.load(&name)?;
                Claim::by_hand(store, &d, Timestamp::now())?
                    .start(stores)
                    .map(|_| ())
            }),
            OPEN => {
                let open = self
                    .open()
                    .and_then(|(run, session)| Some((run.folder.clone()?, (*session)?)));
                let Some((folder, session)) = open else {
                    self.error = Some("Its session is gone".into());
                    return Flow::Stay;
                };
                let page = self.again();
                return Flow::then(move |app| {
                    if let Err(e) = app.open_run(Path::new(&folder), session) {
                        app.overlay.open(Self {
                            error: Some(e),
                            ..page
                        });
                    }
                    Ok(true)
                });
            }
            FILE if self.past.is_none() => {
                let path = self.store.path(&name);
                let mut page = self.again();
                page.edited = Some(name);
                return Flow::then(move |app| {
                    app.edit = Some(editor::Request {
                        root: path.parent().unwrap_or(&path).to_owned(),
                        path,
                        top: 0,
                        wrap: true,
                    });
                    app.overlay.open(page);
                    Ok(true)
                });
            }
            STOP => return self.stop(name),
            _ if position >= ROWS => {
                let i = position - ROWS;
                let at = self.past.as_ref().map_or(self.selected, |(_, i)| *i);
                self.choose_row(i);
                if i == at {
                    self.enter();
                }
            }
            _ => {}
        }
        Flow::Stay
    }

    fn stop(&mut self, name: String) -> Flow {
        let Some((run, session)) = self.stoppable() else {
            self.error = Some("Its session is gone".into());
            return Flow::Stay;
        };
        let run = run.clone();
        let title = format!("Stop run {} of {name}?", run.id);
        let text = match session {
            Some(session) => format!("Session #{session} closes, and what runs in it ends."),
            None => "It is still starting. No session opens.".into(),
        };
        let mut page = self.again();
        Flow::then(move |app| {
            let choices = vec![('s', "Stop")];
            let ask = Ask::new(title, "", vec![text], choices, move |app, choice| {
                if choice.is_some() {
                    page.act(move |store, _| runner::stop(store, &name, &run));
                }
                app.overlay.open(page);
                Ok(true)
            });
            app.overlay.open(ask);
            Ok(true)
        })
    }

    fn seen(&mut self, seen: Seen) {
        // Rows can come and go. The selection stays with its automation, and
        // with its run.
        let name = match &self.past {
            Some((name, _)) => Some(name.clone()),
            None => self.row().map(|r| r.name.clone()),
        };
        let id = self.run().map(|(run, _)| run.id).or(self.kept.take());
        self.rows = seen.rows;
        self.on = seen.on;
        self.loaded = true;
        let at = |r: &Row| Some(&r.name) == name.as_ref();
        match self.rows.iter().position(at) {
            Some(i) => self.selected = i,
            None => self.past = None,
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        if let (Some((_, i)), Some(row)) = (&mut self.past, self.rows.get(self.selected)) {
            let same = row.runs.iter().position(|(r, _)| Some(r.id) == id);
            // The newest stays chosen when a newer one comes.
            if *i > 0 {
                *i = same.unwrap_or(*i);
            }
            *i = (*i).min(row.runs.len().saturating_sub(1));
        }
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.acting > 0 || self.reading || !self.loaded
    }
}

impl Overlay for Page {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        ui::automations::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let hit = match &event {
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Flow::Close);
                }
                Key::Esc if self.past.take().is_some() => self.error = None,
                Key::Esc => return Ok(Flow::Close),
                Key::Up => self.step(-1),
                Key::Down => self.step(1),
                _ if lists::UP.pressed(&k) => self.step(-1),
                _ if lists::DOWN.pressed(&k) => self.step(1),
                Key::PageUp => self.step(-5),
                Key::PageDown => self.step(5),
                // These change something, so a held key counts once.
                _ if k.kind == KeyEventKind::Repeat => {}
                Key::Enter => self.enter(),
                _ if keys::SWITCH.pressed(&k) => return Ok(self.choose(SWITCH)),
                _ if keys::RUN.pressed(&k) => return Ok(self.choose(RUN)),
                _ if keys::OPEN.pressed(&k) => return Ok(self.choose(OPEN)),
                _ if keys::FILE.pressed(&k) => return Ok(self.choose(FILE)),
                _ if keys::STOP.pressed(&k) => return Ok(self.choose(STOP)),
                _ => {}
            },
            Event::Mouse(m) => match (m.kind, hit) {
                (MouseEventKind::ScrollUp, _) => self.step(-1),
                (MouseEventKind::ScrollDown, _) => self.step(1),
                (_, Some(Action::Cancel)) if self.past.take().is_some() => self.error = None,
                (_, Some(Action::Cancel)) => return Ok(Flow::Close),
                (_, Some(Action::Submit)) => self.enter(),
                (_, Some(Action::Choice(i))) => return Ok(self.choose(i)),
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let mut changed = false;
        while let Ok(done) = self.done.1.try_recv() {
            changed = true;
            match done {
                Done::Seen(seen) => {
                    self.reading = false;
                    match seen {
                        Ok(seen) => self.seen(seen),
                        Err(e) => {
                            self.loaded = true;
                            self.error = Some(clean(&e));
                        }
                    }
                }
                Done::Acted(result) => {
                    self.acting -= 1;
                    self.read = None;
                    if let Err(e) = result {
                        self.error = Some(clean(&e.replace('\n', " ")));
                    }
                }
                Done::Log(title, lines) => {
                    let mut page = self.again();
                    // Nothing else may get lost with this page.
                    page.done = std::mem::replace(&mut self.done, mpsc::channel());
                    page.acting = self.acting - 1;
                    page.reading = self.reading;
                    return Some(Flow::then(move |app| {
                        let note = "The end of its output. slc auto logs prints all that was kept.";
                        app.overlay
                            .open(Ask::new(title, note, lines, vec![], move |app, _| {
                                app.overlay.open(page);
                                Ok(true)
                            }));
                        Ok(true)
                    }));
                }
            }
        }
        if !self.reading && self.read.is_none_or(|at| at.elapsed() >= REFRESH) {
            self.read();
        }
        changed.then_some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        !self.loaded || self.acting > 0
    }

    fn outlives_session(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
