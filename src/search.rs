//! Search the contents of a worktree. Each worktree keeps its last query and
//! results, so that one can be opened after another.
pub mod pattern;
mod run;

use crate::keys;
use crate::{
    App, Page,
    files::{Column, Place},
    viewport::Viewport,
    widgets::{Edit, TextField},
};
use crossterm::event::{Event, KeyCode as Key, KeyEvent, KeyModifiers};
pub use run::{Hit, LIMIT, Request};
use run::{Run, Update};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const QUERY: usize = 1024;
/// How long typing has to pause before a search starts.
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Focus {
    #[default]
    Query,
    Include,
    Exclude,
    Results,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Toggle {
    Case,
    Word,
    Regex,
}

/// The matches in one file, in the order of its lines.
pub struct Group {
    pub path: PathBuf,
    pub hits: Vec<Hit>,
    pub folded: bool,
}

/// A row of the results: a file, or one of its matches.
pub type Row = (usize, Option<usize>);

#[derive(Default)]
pub struct Search {
    pub query: TextField,
    pub include: TextField,
    pub exclude: TextField,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub focus: Focus,
    /// Sorted by path.
    pub groups: Vec<Group>,
    pub count: usize,
    pub tool: &'static str,
    /// None while a search runs. True when the limit ended it.
    pub result: Option<Result<bool, String>>,
    pub cursor: Row,
    pub view: Viewport,
    /// The user moved the cursor, so new results leave it on its row.
    chosen: bool,
    /// The match under the cursor was shown.
    opened: bool,
    /// What the results on screen answer.
    shown: Option<Request>,
    due: Option<Instant>,
    run: Option<Run>,
}

impl Search {
    pub fn request(&self) -> Request {
        Request {
            text: self.query.to_string(),
            include: self.include.to_string(),
            exclude: self.exclude.to_string(),
            case: self.case,
            word: self.word,
            regex: self.regex,
        }
    }

    pub fn running(&self) -> bool {
        self.run.is_some() || self.due.is_some()
    }

    /// Search after a pause. The old program stops now.
    fn change(&mut self) {
        self.run = None;
        self.due = Some(Instant::now() + PAUSE);
    }

    pub fn start(&mut self, root: PathBuf) {
        let request = self.request();
        self.due = None;
        self.groups.clear();
        self.count = 0;
        self.result = None;
        self.cursor = (0, None);
        self.view = Viewport::default();
        self.chosen = false;
        self.opened = false;
        self.run = (!request.text.is_empty()).then(|| Run::start(root, request.clone()));
        self.shown = Some(request);
    }

    pub fn toggle(&mut self, option: Toggle) {
        let option = match option {
            Toggle::Case => &mut self.case,
            Toggle::Word => &mut self.word,
            Toggle::Regex => &mut self.regex,
        };
        *option = !*option;
        self.change();
    }

    /// Whether the results are, or are about to be, those of the fields.
    fn answers(&self) -> bool {
        let known = self.run.is_some() || self.result.is_some();
        self.due.is_none() && known && self.shown.as_ref() == Some(&self.request())
    }

    /// Closing the tab ends its search half way. Search again when it is back.
    pub fn resume(&mut self) {
        if !self.running() && !self.answers() {
            self.change();
        }
    }

    /// Collect results. `open` is whether the tab still exists.
    fn poll(&mut self, root: &std::path::Path, open: bool) -> bool {
        if !open {
            self.run = None;
            self.due = None;
            return false;
        }
        if self.due.is_some_and(|due| Instant::now() >= due) {
            self.due = None;
            if !self.answers() {
                self.start(root.to_owned());
                return true;
            }
        }
        let mut changed = false;
        // A burst of results leaves time for keys in between.
        for _ in 0..8 {
            let Some(update) = self.run.as_ref().and_then(Run::next) else {
                break;
            };
            changed = true;
            match update {
                Update::Started(tool) => self.tool = tool,
                Update::Hits(hits) => hits.into_iter().for_each(|hit| self.add(hit)),
                Update::Done(result) => {
                    self.result = Some(result);
                    self.run = None;
                }
            }
        }
        changed
    }

    fn add(&mut self, hit: Hit) {
        self.count += 1;
        match self.groups.binary_search_by(|g| g.path.cmp(&hit.path)) {
            Ok(i) => {
                let hits = &mut self.groups[i].hits;
                // Each program reports the lines of a file in order.
                hits.push(hit);
            }
            Err(i) => {
                if self.chosen && i <= self.cursor.0 {
                    self.cursor.0 += 1;
                }
                let group = Group {
                    path: hit.path.clone(),
                    hits: vec![hit],
                    folded: false,
                };
                self.groups.insert(i, group);
            }
        }
        if !self.chosen {
            self.cursor = (0, Some(0));
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        for (i, group) in self.groups.iter().enumerate() {
            rows.push((i, None));
            if !group.folded {
                rows.extend((0..group.hits.len()).map(|n| (i, Some(n))));
            }
        }
        rows
    }

    pub fn select(&mut self, row: Row) {
        self.opened &= self.cursor == row;
        self.cursor = row;
        self.chosen = true;
        self.view.follow();
    }

    fn move_by(&mut self, delta: isize) {
        let rows = self.rows();
        let at = rows.iter().position(|r| *r == self.cursor).unwrap_or(0);
        let next = at.saturating_add_signed(delta);
        if let Some(&row) = rows.get(next.min(rows.len().saturating_sub(1))) {
            self.select(row);
        }
    }

    fn fold(&mut self, folded: bool) {
        let file = self.cursor.0;
        if let Some(group) = self.groups.get_mut(file) {
            group.folded = folded;
            if folded {
                self.select((file, None));
            }
        }
    }

    /// Go to a neighbouring match, past the ends of files. The first call
    /// stays on a match that was not shown yet.
    fn step(&mut self, delta: i32) {
        let hits: Vec<Row> = self
            .groups
            .iter()
            .enumerate()
            .flat_map(|(i, g)| (0..g.hits.len()).map(move |n| (i, Some(n))))
            .collect();
        if hits.is_empty() {
            return;
        }
        // A file row sorts before its matches.
        let at = hits.partition_point(|row| *row < self.cursor);
        let here = hits.get(at) == Some(&self.cursor);
        let next = match (delta > 0, here) {
            (_, true) if !self.opened => at,
            (true, true) => (at + 1) % hits.len(),
            (true, false) => at % hits.len(),
            (false, _) => (at + hits.len() - 1) % hits.len(),
        };
        let row = hits[next];
        self.groups[row.0].folded = false;
        self.select(row);
    }

    fn target(&mut self) -> Option<(PathBuf, Place)> {
        let (file, hit) = self.cursor;
        let hit = self.groups.get(file)?.hits.get(hit?)?;
        self.opened = true;
        let length = hit.ranges.first().map_or(0, |r| r.len());
        let place = Place {
            line: hit.line,
            column: Column::Bytes(hit.column, length),
        };
        Some((hit.path.clone(), place))
    }

    fn field(&mut self) -> Option<&mut TextField> {
        match self.focus {
            Focus::Query => Some(&mut self.query),
            Focus::Include => Some(&mut self.include),
            Focus::Exclude => Some(&mut self.exclude),
            Focus::Results => None,
        }
    }
}

/// What a key on the page asks for beyond the page itself.
enum Reply {
    Handled,
    /// A command of the window may use it.
    Ignored,
    Start,
    Open,
}

impl Search {
    fn key(&mut self, key: &KeyEvent) -> Reply {
        use Focus::*;
        let options = [
            (keys::search::CASE, Toggle::Case),
            (keys::search::WORD, Toggle::Word),
            (keys::search::REGEX, Toggle::Regex),
        ];
        if let Some((_, option)) = options.into_iter().find(|(s, _)| s.pressed(key)) {
            self.toggle(option);
            return Reply::Handled;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return Reply::Ignored;
        }
        let up = key.code == Key::Up || keys::lists::UP.pressed(key);
        let down = key.code == Key::Down || keys::lists::DOWN.pressed(key);
        let order = [Query, Include, Exclude, Results];
        let at = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        match key.code {
            Key::Tab if at < 3 => self.focus = order[at + 1],
            Key::BackTab if at > 0 => self.focus = order[at - 1],
            Key::Enter if at < 3 => {
                self.focus = Results;
                if !self.answers() {
                    return Reply::Start;
                }
            }
            Key::Down if at < 3 => self.focus = Results,
            Key::Up if at < 3 => {}
            Key::Esc if at < 3 => self.focus = Results,
            _ if at < 3 => return self.edit(key),
            _ if !key.modifiers.is_empty() => return Reply::Ignored,
            Key::Enter => match self.cursor.1 {
                Some(_) => return Reply::Open,
                None => {
                    let folded = self.groups.get(self.cursor.0).is_some_and(|g| g.folded);
                    self.fold(!folded);
                }
            },
            _ if up && self.rows().first().is_none_or(|r| *r == self.cursor) => {
                self.focus = Query;
            }
            _ if up => self.move_by(-1),
            _ if down => self.move_by(1),
            Key::PageUp => self.move_by(-10),
            Key::PageDown => self.move_by(10),
            Key::Home => self.move_by(isize::MIN),
            Key::End => self.move_by(isize::MAX),
            Key::Left => self.fold(true),
            Key::Right => self.fold(false),
            _ => return Reply::Ignored,
        }
        Reply::Handled
    }

    fn edit(&mut self, key: &KeyEvent) -> Reply {
        let Some(field) = self.field() else {
            return Reply::Ignored;
        };
        let old = field.clone();
        match field.key(key) {
            Ok(Edit::Ignored) => return Reply::Ignored,
            Ok(Edit::Changed) if field.len() > QUERY => *field = old,
            Ok(Edit::Changed) if *field != *old => self.change(),
            _ => {}
        }
        Reply::Handled
    }

    fn paste(&mut self, text: &str) {
        // The first line is what can match.
        let line = text.lines().find(|l| !l.is_empty()).unwrap_or_default();
        if let Some(field) = self.field() {
            field.insert_clipped(line, QUERY);
            self.change();
        }
    }
}

impl App {
    /// Keys for the search tab. None leaves the event to the window.
    pub fn search_input(&mut self, event: &Event) -> Option<Result<bool, String>> {
        let w = self.trees.get_mut(self.selected)?;
        if self.focus_right || w.page() != Some(&Page::Search) {
            return None;
        }
        let reply = match event {
            Event::Paste(text) => {
                w.search.paste(text);
                Reply::Handled
            }
            Event::Key(key) => w.search.key(key),
            _ => return None,
        };
        match reply {
            Reply::Ignored => return None,
            Reply::Handled => {}
            Reply::Start => w.search.start(w.files.root().to_owned()),
            Reply::Open => return Some(self.open_hit().map(|_| true)),
        }
        self.error = None;
        Some(Ok(true))
    }

    pub fn open_hit(&mut self) -> Result<(), String> {
        let w = self.current_mut();
        let Some((path, place)) = w.search.target() else {
            return Ok(());
        };
        let path = w.files.root().join(path);
        self.open_file(&path, Some(place))
    }

    pub fn step_hit(&mut self, delta: i32) -> Result<(), String> {
        self.current_mut().search.step(delta);
        self.open_hit()
    }

    pub fn poll_search(&mut self) -> bool {
        let selected = self.selected;
        let mut changed = false;
        for (i, w) in self.trees.iter_mut().enumerate() {
            if w.search.running() {
                let open = w.tabs.iter().any(|tab| tab.page == Page::Search);
                changed |= w.search.poll(w.files.root(), open) && i == selected;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests;
