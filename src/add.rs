//! Worktree creation is shared by the interactive form and the headless command.
use crate::{
    Action, App, create,
    overlay::{Flow, Overlay},
    project_settings::{Settings, Stores},
    projects::Tree,
    sessions::clean,
    ui::{self, Layout},
    widgets::{Edit, Refused, TextField},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::Frame;
use std::{path::PathBuf, sync::mpsc, thread};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Branch,
    Base,
    Path,
}

#[derive(Clone)]
pub struct Request {
    pub stores: Stores,
    pub source: Tree,
    pub branch: TextField,
    pub base: TextField,
    pub existing: bool,
    pub path: TextField,
}

impl Request {
    pub fn new(source: Tree, stores: Stores) -> Self {
        Self {
            stores,
            source,
            branch: Default::default(),
            base: Default::default(),
            existing: false,
            path: Default::default(),
        }
    }

    pub fn target(&self, settings: &Settings) -> PathBuf {
        if !self.path.is_empty() {
            return self.source.root.join(&*self.path);
        }
        settings.folder(&self.branch)
    }
    pub fn run(self) -> Result<PathBuf, String> {
        let settings = self.stores.load(&self.source.project);
        let base = match (self.existing, &*self.base) {
            (true, _) => None,
            (_, "") => Some(settings.base().unwrap_or("HEAD")),
            (_, base) => Some(base),
        };
        let target = self.target(&settings);
        create::create(&self.source.root, &self.branch, base, &target)
    }
}

pub struct Form {
    pub request: Request,
    pub field: Field,
    pub error: Option<String>,
    /// Defaults for the hints. They are read once the form is open.
    pub settings: Option<Settings>,
    load: Option<mpsc::Receiver<Settings>>,
    job: Option<mpsc::Receiver<Result<PathBuf, String>>>,
}

impl Form {
    pub fn new(tree: Tree, stores: Stores) -> Self {
        let (tx, load) = mpsc::channel();
        let (project, from) = (tree.project.clone(), stores.clone());
        thread::spawn(move || {
            let _ = tx.send(from.load(&project));
        });
        Self {
            request: Request::new(tree, stores),
            field: Field::Branch,
            error: None,
            settings: None,
            load: Some(load),
            job: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn submit(&mut self) {
        if self.busy() {
            return;
        }
        if self.request.branch.is_empty() {
            self.error = Some("Enter a branch name".into());
            self.focus(Field::Branch);
            return;
        }
        self.error = None;
        let req = self.request.clone();
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(req.run());
        });
    }
    fn finished(&mut self) -> Option<Result<PathBuf, String>> {
        let result = match self.job.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("Creation interrupted. Check your worktrees.".to_string()),
        };
        self.job = None;
        Some(result.map_err(|e| clean(&e.replace('\n', " "))))
    }
    pub fn focus(&mut self, field: Field) {
        self.field = field;
        self.input().move_to_end();
    }
    pub fn step(&mut self, forward: bool) {
        use Field::*;
        let next = match (self.field, forward) {
            (Branch, true) if !self.request.existing => Base,
            (Path, false) if !self.request.existing => Base,
            (Base, true) | (Branch, _) => Path,
            _ => Branch,
        };
        self.focus(next);
    }
    fn input(&mut self) -> &mut TextField {
        match self.field {
            Field::Branch => &mut self.request.branch,
            Field::Base => &mut self.request.base,
            Field::Path => &mut self.request.path,
        }
    }
    fn edited(&mut self, result: Result<Edit, Refused>) {
        match result {
            Ok(Edit::Changed) => self.error = None,
            Ok(_) => {}
            Err(_) => self.error = Some("Use a single line of up to 4096 bytes".into()),
        }
    }
}

impl Form {
    fn choose(&mut self, app: &App, action: Action) -> Flow {
        match action {
            Action::Cancel => return Flow::Close,
            Action::Existing(existing) => {
                self.request.existing = existing;
                self.error = None;
                self.focus(Field::Branch)
            }
            Action::Input(field) => self.focus(field),
            Action::Submit => {
                let req = &self.request;
                if req.existing
                    && req.path.is_empty()
                    && let Some(w) = app.trees.iter().find(|w| {
                        w.tree.project == req.source.project && req.branch == *w.tree.branch
                    })
                {
                    return reveal(w.tree.root.clone());
                }
                self.submit()
            }
            _ => (),
        }
        Flow::Stay
    }
}

fn reveal(path: PathBuf) -> Flow {
    Flow::then(|app| app.reveal(path).map(|()| true))
}

impl Overlay for Form {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        ui::add::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        if self.busy() {
            return Ok(Flow::Stay);
        }
        if matches!(&event, Event::Key(k) if k.code == Key::Esc) {
            return Ok(Flow::Close);
        }
        if app.layout.body.is_empty() {
            return Ok(Flow::Stay);
        }
        match event {
            Event::Paste(text) => {
                let result = self.input().insert(&text).map(|()| Edit::Changed);
                self.edited(result);
            }
            Event::Key(k) => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Char('c') if ctrl => return Ok(Flow::Close),
                    Key::Tab | Key::Down => self.step(true),
                    Key::BackTab | Key::Up => self.step(false),
                    Key::Enter if k.kind == KeyEventKind::Press => {
                        return Ok(self.choose(app, Action::Submit));
                    }
                    Key::F(2) => {
                        let next = !self.request.existing;
                        return Ok(self.choose(app, Action::Existing(next)));
                    }
                    _ => {
                        let result = self.input().key(&k);
                        self.edited(result);
                    }
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                if let Some(action) = app.layout.hit((m.column, m.row).into()) {
                    return Ok(self.choose(app, action));
                }
            }
            _ => (),
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if let Some(Ok(settings)) = self.load.as_ref().map(mpsc::Receiver::try_recv) {
            self.load = None;
            self.settings = Some(settings);
            return Some(Flow::Stay);
        }
        match self.finished()? {
            Ok(path) => Some(reveal(path)),
            Err(error) => {
                self.error = Some(error);
                Some(Flow::Stay)
            }
        }
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
