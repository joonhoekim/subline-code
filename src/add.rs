//! Worktree creation is shared by the interactive form and the headless command.
use crate::{create, projects::Tree, sessions::clean};
use std::{path::PathBuf, sync::mpsc, thread};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Branch,
    Base,
    Path,
}

#[derive(Clone)]
pub struct Request {
    pub source: Tree,
    pub branch: String,
    pub base: String,
    pub existing: bool,
    pub path: String,
}

impl Request {
    pub fn new(source: Tree) -> Self {
        Self {
            source,
            branch: String::new(),
            base: String::new(),
            existing: false,
            path: String::new(),
        }
    }

    pub fn target(&self) -> PathBuf {
        if !self.path.is_empty() {
            return self.source.root.join(&self.path);
        }
        let mut name = self
            .source
            .project
            .file_name()
            .unwrap_or_default()
            .to_owned();
        name.push("-");
        name.push(self.branch.replace('/', "-"));
        self.source.project.with_file_name(name)
    }
    pub fn run(self) -> Result<PathBuf, String> {
        let base = if self.existing {
            None
        } else if self.base.is_empty() {
            Some("HEAD")
        } else {
            Some(self.base.as_str())
        };
        create::create(&self.source.root, &self.branch, base, &self.target())
    }
}

pub struct Form {
    pub request: Request,
    pub field: Field,
    pub cursor: usize,
    pub error: Option<String>,
    job: Option<mpsc::Receiver<Result<PathBuf, String>>>,
}

impl Form {
    pub fn new(tree: Tree) -> Self {
        Self {
            request: Request::new(tree),
            field: Field::Branch,
            cursor: 0,
            error: None,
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
    pub fn poll(&mut self) -> Option<Result<PathBuf, String>> {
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
        self.cursor = self.text().len();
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
    pub fn text(&self) -> &str {
        match self.field {
            Field::Branch => &self.request.branch,
            Field::Base => &self.request.base,
            Field::Path => &self.request.path,
        }
    }
    pub fn edit(&mut self, key: crossterm::event::KeyCode, ctrl: bool) {
        use crossterm::event::KeyCode::*;
        let prev = self.text()[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.text()[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match key {
            Left => self.cursor = prev,
            Right => self.cursor = next,
            Home => self.cursor = 0,
            End => self.cursor = self.text().len(),
            Backspace => self.replace(prev, self.cursor, ""),
            Delete => self.replace(self.cursor, next, ""),
            Char('u') if ctrl => self.replace(0, self.text().len(), ""),
            Char(c) if !ctrl && !c.is_control() => self.insert(&c.to_string()),
            _ => (),
        }
    }
    pub fn insert(&mut self, s: &str) {
        if s.chars().any(char::is_control) || self.text().len() + s.len() > 4096 {
            self.error = Some("Use a single line of up to 4096 bytes".into());
            return;
        }
        self.replace(self.cursor, self.cursor, s)
    }
    fn replace(&mut self, from: usize, to: usize, s: &str) {
        let text = match self.field {
            Field::Branch => &mut self.request.branch,
            Field::Base => &mut self.request.base,
            Field::Path => &mut self.request.path,
        };
        text.replace_range(from..to, s);
        self.cursor = from + s.len();
        self.error = None;
    }
}
