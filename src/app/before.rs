//! Opening sessions from before a reboot again.
use super::*;

use crate::before::{self, Entry, Key as EntryKey, Spot, dialog::Dialog};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BeforeAction {
    /// The list of the current worktree.
    Show,
    // The dialog handles these.
    Dismiss,
    Screen,
}

fn any(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    tree.is_some_and(|w| app.before.of(&w.tree.root).next().is_some())
}

pub const SHOW: Command = Command {
    id: "before.show",
    name: "Sessions from before",
    place: Place::Window,
    bindings: &[char('B')],
    help: HelpRow::Own,
    action: |app| any(app).then_some(Action::Before(BeforeAction::Show)),
    available: any,
};

/// Sessions that are being opened again.
pub struct Reopening {
    root: PathBuf,
    /// Noting what is open can forget them before the sessions are here.
    spots: Vec<Spot>,
    work: Option<Receiver<Opened>>,
    /// The entries and their new numbers, once they started.
    opened: Vec<(Entry, u64)>,
    since: Instant,
}

struct Opened {
    opened: Vec<(Entry, u64)>,
    error: Option<String>,
}

/// Start each one. What fails is offered again.
fn open(keys: &[EntryKey], running: &[Session]) -> Opened {
    let entries = match before::claim(keys) {
        Ok(entries) => entries,
        Err(e) => {
            return Opened {
                opened: vec![],
                error: Some(e),
            };
        }
    };
    let mut error = entries
        .is_empty()
        .then(|| "Another window has opened these already".to_owned());
    let mut opened = vec![];
    let mut failed = vec![];
    let (agents, _) = crate::agents::catalog::all();
    for entry in entries {
        match entry.open(&agents, running) {
            Ok(id) => opened.push((entry, id)),
            Err(e) => {
                error.get_or_insert_with(|| format!("{} · {e}", entry.name));
                failed.push(entry);
            }
        }
    }
    let keys: Vec<_> = opened.iter().map(|(e, _)| e.key.clone()).collect();
    if !opened.is_empty()
        && let Err(e) = before::reopened(&opened)
    {
        error.get_or_insert(e);
    }
    for result in [before::put_back(failed), before::forget_screens(&keys)] {
        if let Err(e) = result {
            error.get_or_insert(e);
        }
    }
    Opened { opened, error }
}

impl BeforeAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        if self == Self::Show {
            let root = app.current().tree.root.clone();
            let mut entries: Vec<_> = app.before.of(&root).cloned().collect();
            if !entries.is_empty() {
                // The latest first, and in the order they were made.
                entries.sort_by(|a, b| b.seen.cmp(&a.seen).then(a.key.cmp(&b.key)));
                app.overlay
                    .open(Dialog::open(root, entries, app.reports.clone()));
            }
        }
        Ok(())
    }
}

impl App {
    pub fn reopen(&mut self, root: PathBuf, keys: Vec<EntryKey>) {
        if self.reopening.is_some() {
            return;
        }
        self.error = None;
        self.before.entries.retain(|e| !keys.contains(&e.key));
        let (tx, rx) = mpsc::channel();
        let running = self.reports.clone();
        std::thread::spawn(move || {
            let _ = tx.send(open(&keys, &running));
        });
        self.reopening = Some(Reopening {
            spots: self.before.spots.clone(),
            root,
            work: Some(rx),
            opened: vec![],
            since: Instant::now(),
        });
    }

    pub fn poll_reopening(&mut self) -> bool {
        let Some(reopening) = &mut self.reopening else {
            return false;
        };
        if let Some(work) = &reopening.work {
            match work.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return false,
                Ok(result) => {
                    self.error = result.error.map(|e| clean(&e));
                    reopening.opened = result.opened;
                }
                Err(_) => self.error = Some("Session launcher unavailable".into()),
            }
            reopening.work = None;
            reopening.since = Instant::now();
        }
        // Tabs need their sessions in the list. One that ends at once never
        // gets there.
        let listed = |id: u64| {
            self.reports
                .iter()
                .any(|s| s.id == id && s.identity.is_some())
        };
        let ready = reopening.opened.iter().all(|(_, id)| listed(*id));
        if !ready && reopening.since.elapsed() < Duration::from_secs(5) {
            return false;
        }
        let Some(done) = self.reopening.take() else {
            return false;
        };
        self.arrange(&done.root, &done.spots, &done.opened);
        true
    }

    /// Put the sessions where their tabs were when the worktree has none yet,
    /// and otherwise beside the tabs that are there.
    pub(crate) fn arrange(&mut self, root: &Path, spots: &[Spot], opened: &[(Entry, u64)]) {
        let Some(index) = self.trees.iter().position(|w| w.tree.root == root) else {
            return;
        };
        if index == self.selected {
            self.remember();
        }
        let w = &mut self.trees[index];
        let numbers: HashMap<u64, u64> = opened.iter().map(|(e, id)| (e.key.id, *id)).collect();
        let daemon = opened.first().map(|(e, _)| &e.key.daemon);
        let one = opened.iter().all(|(e, _)| Some(&e.key.daemon) == daemon);
        let spot = spots
            .iter()
            .find(|s| s.root == root && Some(&s.daemon) == daemon);
        if let Some(spot) = spot
            && one
            && w.tabs.is_empty()
        {
            spot.place.restore(w, &self.reports, &numbers);
        }
        for (_, id) in opened {
            let page = Page::Terminal(*id);
            if self.reports.iter().any(|s| s.id == *id) && !w.tabs.iter().any(|t| t.page == page) {
                w.open(page);
            }
        }
        self.regroup();
        if index == self.selected {
            self.focus_right = false;
            if let Err(e) = self.load() {
                self.error = Some(clean(&e));
            }
        }
    }
}
