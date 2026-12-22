//! Remove several worktrees at once. The list proposes what can go and says
//! why, and every worktree goes through the look of a single removal. One with
//! something to lose can only be removed by itself.
mod draw;
mod work;

use crate::{
    Action, App,
    app::{WorktreeAction, worktrees::linked},
    facts,
    keys::cleanup,
    labels,
    overlay::{Flow, Overlay},
    project_settings::{Script, Settings, Stores},
    projects::Tree,
    remove,
    sessions::clean,
    ui::{Layout, label},
    widgets::List,
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::UNIX_EPOCH,
};

const DAY: u64 = 24 * 60 * 60;
/// Nobody has worked there for so many days.
const LONG: u64 = 30;
/// Each look starts Git several times.
const READERS: usize = 3;

/// Position of a row among the choices of the dialog.
const ROW: usize = 100;
const ALL: usize = 1;

/// What the look found.
pub struct Looked {
    settings: Settings,
    report: remove::Report,
}

enum Found {
    Looking,
    /// Nothing is lost.
    Clear(Box<Looked>),
    /// Why it cannot go together with others.
    Kept(String),
}

struct Row {
    tree: Tree,
    name: String,
    /// Why it can go. Empty for one the user chose.
    reason: String,
    found: Found,
    picked: bool,
}

struct Reply {
    index: usize,
    /// None when there is no reason to propose it.
    reason: Option<String>,
    found: Found,
}

pub struct Dialog {
    /// Everything that is looked at, in the order of the list.
    rows: Vec<Row>,
    /// Those to show, in the order in which the answers came. A row never
    /// moves once it is there.
    shown: Vec<usize>,
    waiting: usize,
    /// The user chose the worktrees, so they need no reason.
    chosen: bool,
    replies: mpsc::Receiver<Reply>,
    stop: Arc<AtomicBool>,
    list: List,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// What a reader needs to know of a worktree.
struct Question {
    index: usize,
    tree: Tree,
    /// The pull request that has its commits.
    merged: Option<String>,
    used: u64,
    chosen: bool,
}

fn modified(path: &Path) -> u64 {
    let time = path.metadata().and_then(|m| m.modified()).ok();
    let time = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    time.map_or(0, |t| t.as_secs())
}

/// When somebody last did something there that Git or this workbench noticed.
fn last_use(root: &Path, facts: &facts::Facts, used: u64) -> u64 {
    let git = |name: &str| {
        let args = ["rev-parse", "--git-path", name];
        let path = crate::changes::output(root, &args).ok()?;
        let path = String::from_utf8(path).ok()?;
        Some(modified(&root.join(path.trim_end())))
    };
    let git = ["index", "logs/HEAD"].map(|name| git(name).unwrap_or(0));
    git.into_iter().fold(facts.commit.max(used), u64::max)
}

fn reason(question: &Question, now: u64) -> Option<String> {
    let root = &question.tree.root;
    if root.symlink_metadata().is_err() {
        return Some("The folder is gone".into());
    }
    if let Some(merged) = &question.merged {
        return Some(merged.clone());
    }
    let facts = facts::read(root)?;
    if let Some(target) = &facts.merged {
        return Some(format!("Merged into {target}"));
    }
    if let Some(target) = remove::squashed(root, &question.tree.project) {
        return Some(format!("{target} has its changes"));
    }
    let days = now.saturating_sub(last_use(root, &facts, question.used)) / DAY;
    (days >= LONG).then(|| format!("Unused for {days} days"))
}

fn look(question: &Question, stores: &Stores) -> Found {
    let found = || -> Result<Found, String> {
        let state = stores.state_dir().ok_or("No state directory")?;
        let project = &question.tree.project;
        let settings = stores.load(project);
        let report = remove::look(&question.tree.root, Some(project), &settings, &state)?;
        if report.own {
            return Ok(Found::Kept("This window runs there".into()));
        }
        if let Some(loss) = report.losses(false).first() {
            return Ok(Found::Kept(loss.title.clone()));
        }
        if !report.missing && matches!(settings.script("archive"), Script::Unapproved(_)) {
            let text = "Its archive command waits for your approval";
            return Ok(Found::Kept(text.into()));
        }
        Ok(Found::Clear(Box::new(Looked { settings, report })))
    };
    found().unwrap_or_else(|e| Found::Kept(clean(&e.replace('\n', " "))))
}

impl Dialog {
    /// Look for worktrees that can go.
    pub fn propose(app: &App) -> Self {
        let linked = |i: &usize| linked(&app.trees[*i].tree);
        Self::open(app, (0..app.trees.len()).filter(linked).collect(), false)
    }

    /// Ask about these.
    pub fn of(app: &App, roots: &[PathBuf]) -> Self {
        let trees = app.listed_all().into_iter();
        let asked = |i: &usize| linked(&app.trees[*i].tree) && roots.contains(&app.roots[*i]);
        Self::open(app, trees.filter(asked).collect(), true)
    }

    fn open(app: &App, trees: Vec<usize>, chosen: bool) -> Self {
        let mut rows = vec![];
        let mut questions = vec![];
        for (index, i) in trees.into_iter().enumerate() {
            let tree = app.trees[i].tree.clone();
            let change = app.forge.pulls.change(&tree.project, &tree.root);
            let merged = change
                .filter(|c| c.state == subline_forge::change::State::Merged)
                .map(|c| format!("#{} is merged", c.number));
            questions.push(Question {
                index,
                merged,
                used: app.labels.used(&tree.root),
                chosen,
                tree: tree.clone(),
            });
            rows.push(Row {
                name: app.worktree_name(i),
                reason: String::new(),
                found: Found::Looking,
                picked: false,
                tree,
            });
        }
        let waiting = rows.len();
        let (send, replies) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        questions.reverse();
        let questions = Arc::new(Mutex::new(questions));
        for _ in 0..READERS.min(waiting) {
            let (questions, send) = (questions.clone(), send.clone());
            let (stop, stores) = (stop.clone(), app.stores.clone());
            thread::spawn(move || {
                let next = || questions.lock().unwrap().pop();
                while let Some(question) = next().filter(|_| !stop.load(Relaxed)) {
                    let reason = reason(&question, labels::now());
                    let found = if reason.is_some() || question.chosen {
                        look(&question, &stores)
                    } else {
                        Found::Looking
                    };
                    let index = question.index;
                    let reply = Reply {
                        index,
                        reason,
                        found,
                    };
                    if send.send(reply).is_err() {
                        break;
                    }
                }
            });
        }
        Self {
            shown: if chosen {
                (0..waiting).collect()
            } else {
                vec![]
            },
            rows,
            waiting,
            chosen,
            replies,
            stop,
            list: List::default(),
        }
    }

    fn picked(&self) -> usize {
        self.rows.iter().filter(|r| r.picked).count()
    }

    fn can_go(row: &Row) -> bool {
        matches!(row.found, Found::Clear(_))
    }

    fn toggle(&mut self, at: usize) {
        if let Some(&i) = self.shown.get(at) {
            let row = &mut self.rows[i];
            row.picked = !row.picked && Self::can_go(row);
        }
    }

    /// Choose all, or none when all are chosen.
    fn toggle_all(&mut self) {
        let shown = &self.shown;
        let rows = self.rows.iter_mut().enumerate();
        let mut rows: Vec<_> = rows
            .filter(|(i, row)| shown.contains(i) && Self::can_go(row))
            .map(|(_, row)| row)
            .collect();
        let all = rows.iter().all(|row| row.picked);
        rows.iter_mut().for_each(|row| row.picked = !all);
    }

    /// The removal of one worktree, which can also give something up.
    fn alone(&self) -> Option<PathBuf> {
        let row = &self.rows[*self.shown.get(self.list.index)?];
        (!matches!(row.found, Found::Looking)).then(|| row.tree.root.clone())
    }

    fn submit(&mut self) -> Flow {
        if self.picked() == 0 {
            return Flow::Stay;
        }
        let rows = std::mem::take(&mut self.rows).into_iter();
        let looked = rows.filter(|r| r.picked).filter_map(|r| match r.found {
            Found::Clear(looked) => {
                // Branches of several projects can have the same name.
                let name = format!("{} · {}", label(&r.tree.project), r.name);
                Some((name, *looked))
            }
            _ => None,
        });
        let looked: Vec<_> = looked.collect();
        Flow::then(move |app| {
            work::ask(app, looked);
            Ok(true)
        })
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        draw::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let page = usize::from(app.layout.picker_list.height / 2);
        let action = match event {
            Event::Key(k) => match k.code {
                Key::Esc => Some(Action::Cancel),
                Key::Enter => Some(Action::Submit),
                _ if cleanup::PICK.pressed(&k) => {
                    self.toggle(self.list.index);
                    None
                }
                _ if cleanup::ALL.pressed(&k) => Some(Action::Choice(ALL)),
                _ if cleanup::ALONE.pressed(&k) => Some(Action::Choice(0)),
                _ => {
                    self.list.key(&k, self.shown.len(), page);
                    None
                }
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => app.layout.hit((m.column, m.row).into()),
                MouseEventKind::ScrollUp => {
                    self.list.scroll(-1);
                    None
                }
                MouseEventKind::ScrollDown => {
                    self.list.scroll(1);
                    None
                }
                _ => None,
            },
            _ => None,
        };
        match action {
            Some(Action::Cancel) => return Ok(Flow::Close),
            Some(Action::Submit) => return Ok(self.submit()),
            Some(Action::Choice(ALL)) => self.toggle_all(),
            Some(Action::Choice(0)) => {
                if let Some(root) = self.alone() {
                    return Ok(Flow::then(move |app| {
                        let index = app.roots.iter().position(|r| *r == root);
                        let index = index.ok_or("The worktree is gone")?;
                        app.act(Action::Worktrees(WorktreeAction::Remove(index)))
                    }));
                }
            }
            Some(Action::Choice(row)) if row >= ROW => {
                self.list.index = row - ROW;
                self.toggle(row - ROW);
            }
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let mut changed = false;
        while let Ok(reply) = self.replies.try_recv() {
            changed = true;
            self.waiting -= 1;
            let row = &mut self.rows[reply.index];
            row.found = reply.found;
            match reply.reason {
                Some(reason) => row.reason = reason,
                None if self.chosen => {}
                None => continue,
            }
            // Old work that is nowhere else is for the user to choose.
            let finished = !row.reason.starts_with("Unused");
            row.picked = Self::can_go(row) && (self.chosen || finished);
            if !self.chosen {
                self.shown.push(reply.index);
            }
        }
        changed.then_some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.waiting > 0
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
