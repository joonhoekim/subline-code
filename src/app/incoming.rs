//! What commands ask this window to show. The user keeps the keyboard, the
//! pane and the place they are at, and a button in the footer goes to it.
use super::*;

use crate::{
    changes::{Key as ChangeKey, Kind},
    channel::{
        Answer, Ask, Caller, Target, Window,
        server::{Order, Read, Server, Step},
    },
    files::{self, Column, Place},
    saved::Browser,
};
use std::path::Path;
use subline_terminal_proto as wire;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IncomingAction {
    /// Go to what was opened last.
    Show,
    Dismiss,
}

pub const SHOW: Command = Command {
    id: "incoming.show",
    name: "Show what a command opened",
    place: crate::keys::Place::Window,
    bindings: &[char('F').once()],
    help: HelpRow::Own,
    action: |app| {
        let waits = app.incoming.notice.is_some();
        waits.then_some(Action::Incoming(IncomingAction::Show))
    },
    available: |app| app.incoming.notice.is_some(),
};

/// Keys typed for the terminal must not become commands when the focus
/// changes under the user's hands.
const HANDS_OFF: Duration = Duration::from_millis(700);

#[derive(Default)]
pub struct Incoming {
    pub server: Option<Server>,
    pub notice: Option<Notice>,
    /// Drop keys until then.
    pub guard: Option<Instant>,
}

/// Something that was opened and not looked at yet.
pub struct Notice {
    pub label: String,
    root: PathBuf,
    item: Item,
    /// The page was in front already, so only its place is new.
    reading: bool,
}

#[derive(Clone)]
pub(super) enum Item {
    Page(Page, Option<Place>),
    Worktree,
    Artifact(i64),
}

impl IncomingAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        let Some(notice) = app.incoming.notice.take() else {
            return Ok(());
        };
        match self {
            Self::Show => app.go_to(&notice.root, notice.item),
            Self::Dismiss => Ok(()),
        }
    }
}

pub(super) fn place((line, column): (u32, Option<u32>)) -> Place {
    let zero = |n: u32| n.saturating_sub(1) as usize;
    Place {
        line: zero(line),
        column: column.map_or(Column::Whole, |c| Column::Character(zero(c))),
    }
}

fn refuse(reason: impl Into<String>) -> Step {
    Step::Done(Answer::Refused(reason.into()))
}

impl App {
    /// Answer the commands that wait. True redraws the window.
    pub fn poll_incoming(&mut self) -> bool {
        let mut changed = self.forget_seen();
        while let Some(order) = self.incoming.server.as_ref().and_then(Server::next) {
            let Order {
                ask, read, reply, ..
            } = order;
            let step = match ask {
                Ask::Describe { session, path } => Step::Done(Answer::Window(
                    self.describe(session.as_ref(), path.as_deref().map(Path::new)),
                )),
                Ask::Show { target, focus } => {
                    changed = true;
                    self.receive(&target, focus, read)
                }
            };
            let _ = reply.send(step);
        }
        changed
    }

    /// The notice has done its work once its page has the focus.
    fn forget_seen(&mut self) -> bool {
        let front = |n: &Notice| {
            let tree = self.trees.get(self.selected);
            let tree = tree.filter(|w| w.tree.root == n.root);
            tree.is_some_and(|w| match &n.item {
                Item::Page(page, _) => w.page() == Some(page),
                Item::Artifact(_) => false,
                Item::Worktree => true,
            })
        };
        let front = self.incoming.notice.as_ref().is_some_and(front);
        let seen = match &mut self.incoming.notice {
            Some(notice) => {
                notice.reading &= front;
                front && !notice.reading
            }
            None => false,
        };
        if seen {
            self.incoming.notice = None;
        }
        seen
    }

    fn describe(&self, session: Option<&Caller>, path: Option<&Path>) -> Window {
        let daemon = wire::paths::local_socket_path();
        let same = session.filter(|s| Path::new(&s.daemon) == daemon);
        let own = wire::env::own_session().map(|id| id.0);
        Window {
            id: std::process::id(),
            layout: self.incoming.server.as_ref().and_then(|s| s.layout.clone()),
            worktree: (self.trees.get(self.selected)).map(|w| w.tree.root.clone().into()),
            session: own,
            state: crate::tasks::state_dir().unwrap_or_default().into(),
            near: same.and_then(|s| self.near(s.id, own)),
            knows: path.is_some_and(|p| self.index_at(p).is_some()),
        }
    }

    /// How far a session is from one that this window shows, or from the
    /// session the window runs in, which is the parent of the shells it starts.
    fn near(&self, session: u64, own: Option<u64>) -> Option<u32> {
        let mut at = session;
        for depth in 0..32 {
            if self.attached && self.terminal() == Some(at) {
                return Some(depth * 2);
            }
            let page = Page::Terminal(at);
            let mut tabs = self.trees.iter().flat_map(|w| &w.tabs);
            if own == Some(at) || tabs.any(|tab| tab.page == page) {
                return Some(depth * 2 + 1);
            }
            let parent = self.reports.iter().find(|s| s.id == at).map(|s| s.parent);
            let worker = self.workers.iter().find(|w| w.id == at);
            at = parent.unwrap_or(worker.map(|w| w.parent))?;
        }
        None
    }

    fn receive(&mut self, target: &Target, focus: bool, read: Read) -> Step {
        let path = Path::new(match target {
            Target::File { path, .. } | Target::Diff { path } | Target::Worktree { path } => path,
            Target::Artifact { project, .. } => project,
        });
        if !path.is_absolute() {
            return refuse("Expected a full path");
        }
        let looked = read.catalog.is_some();
        if let Some((paths, trees)) = read.catalog
            && paths == self.paths
            && !self.overlay.has(|o| o.holds_projects())
            && self.drag.is_none()
            && let Err(e) = self.replace_catalog(paths, trees)
        {
            return refuse(e);
        }
        let index = match target {
            Target::File { .. } | Target::Diff { .. } => self.index_at(path),
            Target::Worktree { .. } => self.roots.iter().position(|root| root == path),
            Target::Artifact { .. } => self.trees.iter().position(|w| w.tree.project == path),
        };
        let Some(index) = index else {
            if !looked {
                return Step::Discover(self.paths.clone(), self.shared);
            }
            return refuse(format!(
                "{} is in no project of this window. Open its project there first",
                path.display()
            ));
        };
        let w = &self.trees[index];
        let root = w.tree.root.clone();
        let name = |path: &Path| clean(&path.strip_prefix(&root).unwrap_or(path).to_string_lossy());
        let (item, label) = match target {
            Target::File { place: at, .. } => {
                let line = at.map(|(line, _)| format!(":{line}")).unwrap_or_default();
                let page = Page::File(path.into());
                (Item::Page(page, at.map(place)), name(path) + &line)
            }
            Target::Diff { .. } => {
                let Some((_, report)) = read.report.filter(|(scanned, _)| *scanned == root) else {
                    return Step::Scan(root, w.git_children(&self.trees));
                };
                if let Some(error) = &report.error {
                    return refuse(error);
                }
                let relative = path.strip_prefix(&root).unwrap_or(path);
                let kinds = [
                    Kind::Conflicts,
                    Kind::Changes,
                    Kind::Staged,
                    Kind::Committed,
                ];
                let key = kinds
                    .map(|kind| ChangeKey {
                        path: relative.into(),
                        kind,
                    })
                    .into_iter()
                    .find(|key| report.items.iter().any(|item| item.key == *key));
                let Some(key) = key else {
                    return refuse(format!("No changes in {}", name(path)));
                };
                let label = format!("± {}", name(path));
                self.trees[index].set_changes(report);
                (Item::Page(Page::Diff(key), None), label)
            }
            Target::Worktree { .. } => {
                let project = ui::label(&w.tree.project);
                let label = format!("{project} · {}", clean(&w.tree.branch));
                (Item::Worktree, label)
            }
            Target::Artifact { id, title, .. } => {
                (Item::Artifact(*id), format!("#{id} {}", clean(title)))
            }
        };
        // A dialog can hold text the user is writing, and a drag a tab.
        let free = !self.overlay.is_open() && !self.interrupted && self.drag.is_none();
        if focus && free {
            let typing = self.attached || self.is_writing();
            if let Err(e) = self.go_to(&root, item) {
                return refuse(e);
            }
            self.incoming.notice = None;
            self.incoming.guard = typing.then(|| Instant::now() + HANDS_OFF);
            return Step::Done(Answer::Shown(format!("Showing {label}")));
        }
        let mut reading = false;
        if let Item::Page(page, at) = &item {
            let w = &self.trees[index];
            reading = index == self.selected && at.is_some() && w.page() == Some(page);
            let view = match page {
                Page::File(path) => files::first_view(&self.preferences, path),
                _ => Default::default(),
            };
            self.trees[index].offer(page.clone(), view, *at);
        }
        let mut told = format!("Opened {label}. The user keeps the focus");
        if focus {
            told = format!("Opened {label}. A dialog has the focus, so the user goes there later");
        }
        self.incoming.notice = Some(Notice {
            label,
            root,
            item,
            reading,
        });
        Step::Done(Answer::Shown(told))
    }

    pub(super) fn go_to(&mut self, root: &Path, item: Item) -> Result<(), String> {
        let index = self.roots.iter().position(|r| r == root);
        let index = index.ok_or("That worktree is no longer in this window")?;
        if self.selected != index {
            self.switch(index)?;
        }
        match item {
            Item::Page(Page::File(path), at) => self.open_file(&path, at),
            Item::Page(page, _) => {
                self.remember();
                self.current_mut().open(page);
                self.focus_right = false;
                self.load()
            }
            Item::Worktree => Ok(()),
            Item::Artifact(id) => {
                let project = self.current().tree.project.clone();
                self.detach();
                let browser = Browser::at(&project, id).map_err(|e| clean(&e.to_string()))?;
                self.overlay.open(browser);
                Ok(())
            }
        }
    }

    /// Whether to drop a key because the focus has just moved.
    pub fn hands_off(&mut self) -> bool {
        let guarded = self.incoming.guard.is_some_and(|t| Instant::now() < t);
        if !guarded {
            self.incoming.guard = None;
        }
        guarded
    }
}

#[cfg(test)]
mod tests;
