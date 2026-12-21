//! Shared project membership, with selection and tabs owned by the window.
use crate::{
    Action, App,
    picker::{Outcome, Picker},
    projects::{self, Tree},
    registry,
    sessions::clean,
};
use crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

pub enum Prompt {
    Open(Picker),
    Remove(PathBuf),
    Importing(
        mpsc::Receiver<io::Result<(Vec<PathBuf>, Vec<Tree>)>>,
        PathBuf,
    ),
}

impl App {
    pub fn open_picker(&mut self) -> Result<(), String> {
        let folder = env::current_dir()
            .or_else(|_| {
                env::var_os("HOME")
                    .map(PathBuf::from)
                    .ok_or_else(|| io::Error::other("No starting folder"))
            })
            .map_err(|e| e.to_string())?;
        self.project = Some(Prompt::Open(
            Picker::new(&folder).map_err(|e| e.to_string())?,
        ));
        Ok(())
    }

    pub fn poll_picker(&mut self) -> bool {
        match &mut self.project {
            Some(Prompt::Open(p)) => match p.poll(&self.paths) {
                Ok(changed) => changed,
                Err(e) => {
                    self.error = Some(e);
                    true
                }
            },
            Some(Prompt::Importing(rx, first)) => {
                let result = match rx.try_recv() {
                    Ok(r) => r,
                    Err(mpsc::TryRecvError::Empty) => return false,
                    Err(_) => Err(io::Error::other("Import stopped unexpectedly")),
                };
                let first = first.clone();
                self.project = None;
                if let Err(e) = result
                    .map_err(|e| clean(&e.to_string()))
                    .and_then(|(paths, trees)| self.replace_catalog(paths, trees))
                    .and_then(
                        |_| match self.trees.iter().position(|w| w.tree.project == first) {
                            Some(i) => self.switch(i),
                            None => Err("Imported project unavailable".into()),
                        },
                    )
                {
                    self.error = Some(e)
                }
                true
            }
            _ => false,
        }
    }

    pub fn project_event(&mut self, event: Event) -> Result<bool, String> {
        let hit = match &event {
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                self.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        if hit.is_some() || matches!(event, Event::Key(_) | Event::Paste(_)) {
            self.error = None;
        }
        let (paths, preferred) = match self.project.as_mut().unwrap() {
            Prompt::Importing(..) => return Ok(true),
            Prompt::Open(picker) => match picker.event(event, hit, self.layout.picker_rows)? {
                Outcome::Cancel => {
                    self.project = None;
                    return Ok(true);
                }
                Outcome::Stay => return Ok(true),
                Outcome::Add(path) => (registry::add(&path), Some(path)),
                Outcome::Import(selected) => {
                    let first = selected[0].clone();
                    let (send, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = send.send(registry::import(&selected).map(|paths| {
                            let trees = projects::discover(&paths);
                            (paths, trees)
                        }));
                    });
                    self.project = Some(Prompt::Importing(rx, first));
                    return Ok(true);
                }
            },
            Prompt::Remove(path) => {
                let action = match event {
                    Event::Key(k)
                        if k.code == KeyCode::Esc
                            || (k.code == KeyCode::Char('c')
                                && k.modifiers.contains(KeyModifiers::CONTROL)) =>
                    {
                        Some(Action::Cancel)
                    }
                    Event::Key(k) if k.code == KeyCode::Enter => Some(Action::Submit),
                    _ => hit,
                };
                match action {
                    Some(Action::Cancel) => {
                        self.project = None;
                        return Ok(true);
                    }
                    Some(Action::Submit) => (registry::remove(path), None),
                    _ => return Ok(true),
                }
            }
        };
        let paths = paths.map_err(|e| clean(&e.to_string()))?;
        self.project = None;
        self.replace_catalog(paths.clone(), projects::discover(&paths))?;
        if let Some(path) = preferred
            && let Some(i) = self.index_at(&path)
        {
            self.switch(i)?
        }
        Ok(true)
    }

    pub fn index_at(&self, path: &Path) -> Option<usize> {
        self.roots
            .iter()
            .enumerate()
            .filter(|(_, p)| path.starts_with(p))
            .max_by_key(|(_, p)| p.components().count())
            .map(|(i, _)| i)
    }

    pub fn replace_catalog(&mut self, paths: Vec<PathBuf>, trees: Vec<Tree>) -> Result<(), String> {
        self.paths = paths;
        if trees.iter().eq(self.trees.iter().map(|w| &w.tree)) {
            return Ok(());
        }
        self.drag = None;
        self.remember();
        let selected = self.roots.get(self.selected).cloned();
        let mut old: std::collections::HashMap<_, _> = self
            .trees
            .drain(..)
            .map(|w| (w.tree.root.clone(), w))
            .collect();
        for tree in trees {
            let w = if let Some(mut w) = old.remove(&tree.root) {
                w.tree = tree;
                w
            } else {
                crate::Worktree::new(tree)
            };
            self.trees.push(w);
        }
        self.roots = self.trees.iter().map(|w| w.tree.root.clone()).collect();
        let previous = selected.and_then(|p| self.roots.iter().position(|root| root == &p));
        self.selected = previous.unwrap_or_default();
        if previous.is_none() {
            self.interrupted |= self.attached;
            self.detach();
            self.pending = None;
            self.starting = None;
            self.focus_right = false;
            self.wide = false;
            self.passive.clear();
            self.diff.clear();
        }
        if !self.offline {
            let reports = std::mem::take(&mut self.reports);
            self.update(Ok(reports));
        }
        if previous.is_none() && !self.trees.is_empty() {
            self.load()?
        }
        Ok(())
    }
}

// Watch inexpensive metadata on the worker. Git runs only when membership or
// a worktree reference changes, plus an occasional check for missed changes.
fn stamps(paths: &[PathBuf], roots: &[PathBuf]) -> Vec<Option<SystemTime>> {
    let mut times = vec![];
    let mut record = |p: &Path| times.push(fs::metadata(p).and_then(|m| m.modified()).ok());
    for root in paths {
        let git = root.join(".git");
        record(&git.join("HEAD"));
        record(&git.join("worktrees"));
        record(&root.join("worktrees"));
        if !git.exists() {
            record(root)
        }
    }
    for root in roots {
        let dot = root.join(".git");
        if dot.is_file() {
            if let Ok(target) = fs::read_to_string(&dot)
                && let Some(dir) = target.trim().strip_prefix("gitdir: ")
            {
                record(&root.join(dir).join("HEAD"));
            }
        } else {
            record(&dot.join("HEAD"))
        }
    }
    times
}

struct Snapshot {
    paths: Vec<PathBuf>,
    roots: Vec<PathBuf>,
}
struct ResultSet {
    before: Snapshot,
    result: io::Result<Option<(Vec<PathBuf>, Vec<Tree>)>>,
}
pub struct Watch {
    ask: mpsc::SyncSender<Snapshot>,
    results: mpsc::Receiver<ResultSet>,
    next: Instant,
}
impl Watch {
    pub fn start() -> Self {
        let (ask, receive) = mpsc::sync_channel::<Snapshot>(0);
        let (send, results) = mpsc::channel();
        std::thread::spawn(move || {
            let mut last = None;
            let mut full = Instant::now();
            for before in receive {
                let result = registry::read().map(|paths| {
                    let current = stamps(&paths, &before.roots);
                    if paths == before.paths
                        && last.as_ref() == Some(&current)
                        && full > Instant::now()
                    {
                        return None;
                    }
                    last = Some(current);
                    full = Instant::now() + Duration::from_secs(60);
                    let trees = projects::discover(&paths);
                    Some((paths, trees))
                });
                if send.send(ResultSet { before, result }).is_err() {
                    break;
                }
            }
        });
        Self {
            ask,
            results,
            next: Instant::now(),
        }
    }
    pub fn tick(&mut self, app: &mut App) -> bool {
        if app.form.is_some() || app.project.is_some() || app.drag.is_some() {
            return false;
        }
        let mut changed = false;
        if let Ok(set) = self.results.try_recv()
            && set.before.paths == app.paths
            && set.before.roots == app.roots
        {
            match set.result {
                Ok(Some((paths, trees))) => {
                    if let Err(e) = app.replace_catalog(paths, trees) {
                        app.error = Some(clean(&e))
                    }
                    changed = true;
                }
                Err(e) => {
                    app.error = Some(clean(&e.to_string()));
                    changed = true
                }
                Ok(None) => (),
            }
        }
        if Instant::now() >= self.next
            && self
                .ask
                .try_send(Snapshot {
                    paths: app.paths.clone(),
                    roots: app.roots.clone(),
                })
                .is_ok()
        {
            self.next = Instant::now() + Duration::from_millis(800)
        }
        changed
    }
}
