//! The notes of the worktrees this window has shown. Other windows and the
//! command change the same files, so they are read again while on screen.
use super::{
    Book, list,
    store::{self, Answer, Keeper, Op, Seen},
};
use crate::{
    App, Page, Panel,
    background::{Job, Pace},
    sessions::clean,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

pub struct Notes {
    /// None when there is no place to keep them.
    pub folder: Option<PathBuf>,
    books: HashMap<PathBuf, (Arc<Book>, Seen)>,
    empty: Arc<Book>,
    keeper: Option<Keeper>,
    /// Changes with every save, to drop what was read before it.
    generation: u64,
    error: Option<String>,
    /// The last choice for pressing Enter after sent notes.
    pub enter: bool,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            // A test says where its notes go.
            folder: (!cfg!(test))
                .then(crate::tasks::state_dir)
                .and_then(Result::ok),
            books: Default::default(),
            empty: Default::default(),
            keeper: None,
            generation: 0,
            error: None,
            enter: true,
        }
    }
}

impl Notes {
    pub fn book(&self, root: &Path) -> &Arc<Book> {
        self.books.get(root).map_or(&self.empty, |(book, _)| book)
    }

    pub fn save(&mut self, root: &Path, op: Op) -> mpsc::Receiver<Answer> {
        let Some(folder) = &self.folder else {
            let (send, answer) = mpsc::channel();
            let _ = send.send(Err("No folder for private files".into()));
            return answer;
        };
        self.generation += 1;
        let keeper = self.keeper.get_or_insert_with(Keeper::start);
        keeper.save(folder, root, op)
    }

    /// Wait for the last changes before the window closes.
    pub fn finish(&mut self) {
        self.keeper.iter_mut().for_each(Keeper::finish);
    }

    pub fn saving(&self) -> bool {
        self.keeper.as_ref().is_some_and(|k| k.waiting > 0)
    }

    fn set(&mut self, root: PathBuf, book: Book, seen: Seen) -> bool {
        self.error = None;
        let old = self.books.get(&root);
        if old.is_some_and(|(old, _)| **old == book) {
            self.books.get_mut(&root).unwrap().1 = seen;
            return false;
        }
        self.books.insert(root, (Arc::new(book), seen));
        true
    }
}

impl App {
    /// The notes of the selected worktree.
    pub fn book(&self) -> &Arc<Book> {
        self.notes.book(&self.current().tree.root)
    }

    pub fn save_note(&mut self, op: Op) -> mpsc::Receiver<Answer> {
        let root = self.current().tree.root.clone();
        self.notes.save(&root, op)
    }

    pub fn poll_notes(&mut self) -> bool {
        let keeper = self.notes.keeper.as_mut();
        let Some((root, result)) = keeper.and_then(Keeper::finished) else {
            return false;
        };
        self.notes.generation += 1;
        match result {
            Ok(book) => {
                self.notes.set(root, book, Seen::default());
                self.apply_viewed();
            }
            // A form shows the error itself and keeps the text.
            Err(_) if self.overlay.is::<super::form::Form>() => {}
            Err(error) => self.error = Some(clean(&format!("Notes not saved · {error}"))),
        }
        true
    }
}

/// Reads the notes and finds their code again after edits.
pub struct NotesJob {
    folder: PathBuf,
    root: PathBuf,
    seen: Seen,
    generation: u64,
}

type Reply = (PathBuf, u64, Result<(Book, Seen), String>);

impl Job for NotesJob {
    type Reply = Option<Reply>;
    const PACE: Pace = Pace {
        least: Duration::from_secs(1),
        most: Duration::from_secs(4),
    };

    fn urgent(app: &App) -> bool {
        let tree = app.trees.get(app.selected);
        tree.is_some_and(|w| !app.notes.books.contains_key(&w.tree.root))
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let shown = |page: &Page| matches!(page, Page::File(_)) || page.target().is_some();
        let pages = app.layout.geometry.panes.iter();
        let mut pages = pages.filter_map(|pane| w.tabs.get(pane.tab));
        let panel = !app.layout.right.is_empty() && w.panel == Panel::Changes;
        if !panel && !app.overlay.is::<list::Dialog>() && !pages.any(|t| shown(&t.page)) {
            return None;
        }
        let root = w.tree.root.clone();
        Some(Self {
            folder: app.notes.folder.clone()?,
            seen: match app.notes.books.get(&root) {
                Some((_, seen)) => seen.clone(),
                None => Seen::default(),
            },
            generation: app.notes.generation,
            root,
        })
    }

    fn read(self) -> Self::Reply {
        let found = store::poll(&self.folder, &self.root, &self.seen)?;
        Some((self.root, self.generation, found))
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        let Some((root, generation, found)) = reply else {
            return false;
        };
        if generation != app.notes.generation {
            return false;
        }
        match found {
            Ok((book, seen)) => {
                let changed = app.notes.set(root, book, seen);
                if changed {
                    app.apply_viewed();
                }
                changed
            }
            Err(error) => {
                // Say it once, and do not hurry the next read.
                app.notes.books.entry(root).or_default();
                let new = app.notes.error.as_ref() != Some(&error);
                if new {
                    app.error = Some(clean(&error));
                    app.notes.error = Some(error);
                }
                new
            }
        }
    }
}
