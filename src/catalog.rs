//! Shared project membership, with selection and tabs owned by the window.
use crate::{
    App, discovery,
    overlay::{Flow, Overlay},
    picker::{Outcome, Picker},
    projects::{self, Tree},
    registry,
    sessions::clean,
    ui::{self, Layout},
    widgets::Confirm,
};
use crossterm::event::{Event, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    collections::BTreeSet,
    env, fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

pub enum Prompt {
    Open(Picker),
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
        self.overlay.open(Prompt::Open(
            Picker::new(&folder).map_err(|e| e.to_string())?,
        ));
        Ok(())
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
        let folder = self
            .trees
            .get(self.selected)
            .and_then(|w| w.tree.folder.clone());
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
        self.selected = previous
            .or_else(|| folder.and_then(|p| self.roots.iter().position(|root| root == &p)))
            .unwrap_or_default();
        if previous.is_none() {
            if self.overlay.has(|o| o.needs_worktree()) {
                self.close_overlay();
            }
            self.workspace_view.follow();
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

pub fn ask_to_remove(app: &App, path: PathBuf) -> Confirm {
    let grouped = app
        .trees
        .iter()
        .any(|w| w.tree.project == path && w.tree.folder.is_some());
    let (title, note) = if grouped {
        (
            "Remove separate registration?",
            "Still visible under its parent folder.",
        )
    } else {
        (
            "Remove project from all windows?",
            "Files and sessions stay available.",
        )
    };
    Confirm {
        title: title.into(),
        note: note.into(),
        items: vec![path.to_string_lossy().into()],
        button: "Remove",
        run: Box::new(move |_| {
            let paths = registry::remove(&path).map_err(|e| clean(&e.to_string()))?;
            Ok(Flow::then(move |app| {
                app.replace_catalog(paths.clone(), projects::registered(&paths))?;
                Ok(true)
            }))
        }),
    }
}

impl Overlay for Prompt {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        ui::projects::draw(f, layout, app, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let hit = match &event {
            Event::Mouse(m)
                if matches!(
                    m.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) && !app.layout.picker_list.contains((m.column, m.row).into()) =>
            {
                return Ok(Flow::Stay);
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        if hit.is_some() || matches!(event, Event::Key(_) | Event::Paste(_)) {
            app.error = None;
        }
        let visible = app.layout.picker_list.height as usize;
        let (paths, preferred) = match self {
            Prompt::Importing(..) => return Ok(Flow::Stay),
            Prompt::Open(picker) => match picker.event(event, hit, visible)? {
                Outcome::Cancel => return Ok(Flow::Close),
                Outcome::Stay => return Ok(Flow::Stay),
                Outcome::Add(path) => (registry::add_folder(&path), path),
                Outcome::Import(selected) => {
                    let first = selected[0].clone();
                    let (send, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = send.send(registry::import(&selected).map(|paths| {
                            let trees = projects::registered(&paths);
                            (paths, trees)
                        }));
                    });
                    *self = Prompt::Importing(rx, first);
                    return Ok(Flow::Stay);
                }
            },
        };
        let paths = paths.map_err(|e| clean(&e.to_string()))?;
        Ok(Flow::then(move |app| {
            app.replace_catalog(paths.clone(), projects::registered(&paths))?;
            if let Some(i) = app.index_at(&preferred) {
                app.switch(i)?
            }
            Ok(true)
        }))
    }

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        match self {
            Prompt::Open(picker) => match picker.poll(&app.paths) {
                Ok(changed) => changed.then_some(Flow::Stay),
                Err(e) => {
                    app.error = Some(e);
                    Some(Flow::Stay)
                }
            },
            Prompt::Importing(rx, first) => {
                let result = match rx.try_recv() {
                    Ok(r) => r,
                    Err(mpsc::TryRecvError::Empty) => return None,
                    Err(_) => Err(io::Error::other("Import stopped unexpectedly")),
                };
                let first = first.clone();
                Some(Flow::then(move |app| {
                    let (paths, trees) = result.map_err(|e| clean(&e.to_string()))?;
                    app.replace_catalog(paths, trees)?;
                    let i = app.trees.iter().position(|w| w.tree.project == first);
                    app.switch(i.ok_or("Imported project unavailable")?)?;
                    Ok(true)
                }))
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

// Watch inexpensive metadata on the worker. Git runs only when membership or
// a worktree reference changes, plus an occasional check for missed changes.
fn stamps(paths: &[PathBuf], roots: &[PathBuf]) -> Vec<Option<SystemTime>> {
    let mut times = vec![];
    let mut record = |p: &Path| times.push(fs::metadata(p).and_then(|m| m.modified()).ok());
    for root in paths {
        let git = root.join(".git");
        record(&git.join("HEAD"));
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
            record(&dot.join("HEAD"));
            // A discovered project may gain a worktree outside its parent.
            record(&dot.join("worktrees"));
        }
    }
    times
}

// Initialising Git in an existing directory leaves the parent's mtime alone.
// Check direct children less often, without running Git on unchanged folders.
fn child_checkouts(paths: &[PathBuf]) -> BTreeSet<PathBuf> {
    paths
        .iter()
        .filter(|path| !path.join(".git").exists())
        .flat_map(|path| discovery::checkouts(path))
        .collect()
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
            let mut children = BTreeSet::new();
            let mut next_scan = Instant::now();
            let mut full = Instant::now();
            for before in receive {
                let result = registry::read().map(|paths| {
                    let current = stamps(&paths, &before.roots);
                    let now = Instant::now();
                    let unchanged =
                        paths == before.paths && last.as_ref() == Some(&current) && full > now;
                    if unchanged && next_scan > now {
                        return None;
                    }
                    next_scan = now + Duration::from_secs(4);
                    let found = child_checkouts(&paths);
                    if unchanged && children == found {
                        return None;
                    }
                    children = found;
                    last = Some(current);
                    full = Instant::now() + Duration::from_secs(60);
                    let trees = projects::registered(&paths);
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
        if app.overlay.has(|o| o.holds_projects()) || app.drag.is_some() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_git_init_and_external_worktree_changes_under_a_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let folder = base.join("workspace");
        let repo = folder.join("project");
        fs::create_dir_all(&repo).unwrap();
        let other = base.join("other");
        fs::create_dir(&other).unwrap();
        let paths = vec![other, folder.clone()];
        assert!(child_checkouts(&paths).is_empty());
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"]);
        assert_eq!(child_checkouts(&paths), BTreeSet::from([repo.clone()]));
        let mut app = App::new(paths.clone()).unwrap();
        app.switch(app.index_at(&repo).unwrap()).unwrap();
        app.current_mut().panel = crate::Panel::Agents;
        let before = stamps(&paths, &app.roots);
        git(&["worktree", "add", "--detach", "../../external"]);
        assert_ne!(stamps(&paths, &app.roots), before);
        app.replace_catalog(paths.clone(), projects::registered(&paths))
            .unwrap();
        assert!(app.roots.contains(&base.join("external")));
        assert_eq!(app.current().tree.root, repo);
        assert_eq!(app.current().panel, crate::Panel::Agents);
        fs::remove_dir_all(repo.join(".git")).unwrap();
        assert!(child_checkouts(&paths).is_empty());
        app.replace_catalog(paths.clone(), projects::registered(&paths))
            .unwrap();
        assert_eq!(app.current().tree.root, folder);
    }
}
