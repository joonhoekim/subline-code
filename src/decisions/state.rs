//! What waits, as the window knows it. The file of the questions is read when
//! it changed.
use super::{Item, Question, Questions, Request, nudge, questions::Stamp, requests::Watch};
use crate::{
    App,
    background::{Job, Pace},
};
use std::{path::Path, time::Duration};

pub struct Board {
    /// None when there is no place to keep them.
    pub store: Option<Questions>,
    pub questions: Vec<Question>,
    pub requests: Vec<Request>,
    /// None in a test, and before the window runs.
    pub watch: Option<Watch>,
    stamp: Stamp,
    /// Look again at once, after an answer of this window.
    pub again: bool,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            // A test says where its questions are.
            store: (!cfg!(test))
                .then(crate::tasks::state_dir)
                .and_then(Result::ok)
                .map(|dir| Questions::at(&dir)),
            questions: vec![],
            requests: vec![],
            watch: None,
            stamp: None,
            again: false,
        }
    }
}

impl Board {
    /// Everything that waits for the user. Requests come first, as an agent
    /// stands still at each and they run out.
    pub fn items(&self) -> Vec<Item> {
        let open = self.questions.iter().filter(|q| q.open());
        let requests = self.requests.iter().cloned().map(Item::Request);
        requests.chain(open.cloned().map(Item::Question)).collect()
    }

    pub fn count(&self) -> usize {
        self.requests.len() + self.questions.iter().filter(|q| q.open()).count()
    }

    pub fn waits(&self, item: &Item) -> bool {
        self.items().iter().any(|i| i.same(item))
    }

    /// The one after this, around the end. None when no other waits.
    pub fn after(&self, item: &Item) -> Option<Item> {
        let mut items = self.items();
        let at = items.iter().position(|i| i.same(item));
        let next = at.map_or(0, |at| (at + 1) % items.len());
        (next < items.len() && at != Some(next)).then(|| items.swap_remove(next))
    }

    /// Leave out what this window has just answered until it is read again.
    pub fn settled(&mut self, item: &Item) {
        match item {
            Item::Question(done) => self.questions.retain(|q| !q.is(done.id, done.asked_ms)),
            Item::Request(done) => self.requests.retain(|r| r.pending.id != done.pending.id),
        }
        self.stamp = None;
    }
}

impl App {
    /// The worktree something is about: the closest one around its folder.
    pub fn tree_of(&self, root: &Path) -> Option<usize> {
        let trees = self.trees.iter().enumerate();
        trees
            .filter(|(_, w)| root.starts_with(&w.tree.root))
            .max_by_key(|(_, w)| w.tree.root.components().count())
            .map(|(i, _)| i)
    }

    /// What waits at a worktree.
    pub fn waiting_at(&self, tree: usize) -> Vec<Item> {
        let mut items = self.board.items();
        items.retain(|item| self.place_of(item) == Some(tree));
        items
    }

    /// The worktree that shows the session, or the one around its folder.
    pub fn place_of(&self, item: &Item) -> Option<usize> {
        let shows = |id| self.trees.iter().position(|w| w.session(id).is_some());
        let shown = match item {
            Item::Question(_) => None,
            Item::Request(r) => shows(r.pending.asked.session.0),
        };
        shown.or_else(|| self.tree_of(item.root()))
    }

    pub fn poll_requests(&mut self) -> bool {
        let latest = self.board.watch.as_ref().and_then(Watch::latest);
        let Some(requests) = latest else {
            return false;
        };
        self.board.requests = requests;
        true
    }
}

/// Reads the questions, and tells askers that rest about their answers.
pub struct QuestionJob {
    store: Questions,
    stamp: Stamp,
    known: Vec<Question>,
}

impl Job for QuestionJob {
    type Reply = Option<(Stamp, Result<Vec<Question>, String>)>;
    const PACE: Pace = Pace {
        least: Duration::from_secs(1),
        most: Duration::from_secs(4),
    };

    fn urgent(app: &App) -> bool {
        app.board.again
    }

    // A question can come at any time, so this costs one look at a file's
    // date every few seconds.
    fn visible(app: &App) -> Option<Self> {
        Some(Self {
            store: app.board.store.clone()?,
            stamp: app.board.stamp,
            known: app.board.questions.clone(),
        })
    }

    fn read(self) -> Self::Reply {
        nudge(&self.store, &self.known);
        let stamp = self.store.stamp();
        if stamp == self.stamp {
            return None;
        }
        let shelf = self.store.read().map_err(|e| format!("{e:#}"));
        Some((stamp, shelf.map(|s| s.questions)))
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.board.again = false;
        let Some((stamp, questions)) = reply else {
            return false;
        };
        app.board.stamp = stamp;
        match questions {
            Ok(questions) => app.board.questions = questions,
            Err(e) => app.error = Some(crate::sessions::clean(&format!("Questions · {e}"))),
        }
        true
    }
}
