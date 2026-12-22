//! The part of a record that is loaded, where it is scrolled to and its rows.
//! The position is an entry and a row in it, so loading earlier parts does not
//! move the text, and only the entries on screen are laid out.
use super::{
    Kind, edits,
    entries::{Body, Entry, Key, build, span, turn},
    job::{Change, Range, Reply, Request, Want},
    layout::{plain, wrap},
    markdown,
    reader::Line as Record,
    turns::Turn,
};
use crate::{
    Action,
    app::{Part, ReadAction},
    theme,
    tree::fit,
    ui::{Layout, cut, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use unicode_width::UnicodeWidthStr;

/// The bytes of a file one view keeps. Scrolling on drops the other end.
const WINDOW: u64 = 8 * 1024 * 1024;
/// Why a turn cannot be used as a whole.
const CUT: &str = "Scroll up to load the start of this turn first";
/// The rows of a folded edit and of an unfolded result.
const DIFF_ROWS: usize = 12;
const TOOL_ROWS: usize = 400;

type Rows = Rc<Laid>;

/// The rows of an entry and what can be copied from there.
#[derive(Default)]
struct Laid {
    lines: Vec<Line<'static>>,
    copies: Vec<(usize, Part)>,
}

impl std::ops::Deref for Laid {
    type Target = Vec<Line<'static>>;
    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    First,
    Last,
}

pub struct View {
    have: Option<Range>,
    more: bool,
    lines: Vec<Record>,
    entries: Vec<Entry>,
    toggled: HashSet<Key>,
    /// Show the inside of every tool call and thought.
    unfolded: bool,
    anchor: (Key, usize),
    following: bool,
    /// The end that was dropped last. It is not read again before the user
    /// scrolls, or a window with little to show would go back and forth.
    dropped: Option<End>,
    want: Want,
    serial: u64,
    cancel: Arc<AtomicBool>,
    pub query: String,
    hit: Option<u64>,
    pub note: Option<String>,
    size: Cell<(u16, u16)>,
    cache: RefCell<HashMap<Key, (Entry, bool, Rows)>>,
    drawn: Cell<Option<(u16, theme::Theme)>>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            have: None,
            more: false,
            lines: vec![],
            entries: vec![],
            toggled: HashSet::new(),
            unfolded: false,
            anchor: ((0, 0), 0),
            following: true,
            dropped: None,
            want: Want::Follow,
            serial: 0,
            cancel: Default::default(),
            query: String::new(),
            hit: None,
            note: None,
            size: Default::default(),
            cache: Default::default(),
            drawn: Default::default(),
        }
    }
}

impl View {
    pub fn request(&self, path: PathBuf, kind: Kind) -> Request {
        Request {
            path,
            kind,
            have: self.have,
            following: self.following,
            want: self.want.clone(),
            serial: self.serial,
            cancel: self.cancel.clone(),
        }
    }

    pub fn waits(&self) -> bool {
        self.want != Want::Follow
    }

    pub fn searches(&self) -> bool {
        matches!(self.want, Want::Find { .. } | Want::User { .. })
    }

    fn ask(&mut self, want: Want) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Default::default();
        self.serial += 1;
        self.want = want;
    }

    /// Stop looking for something. What is loaded stays.
    pub fn stop(&mut self) {
        if self.searches() {
            self.ask(Want::Follow);
        }
        self.note = None;
        self.hit = None;
        self.query.clear();
    }

    pub fn apply(&mut self, reply: Reply) -> bool {
        // The view moved on while the part was read.
        let current = reply.serial == self.serial;
        let served = if current {
            std::mem::take(&mut self.want)
        } else {
            Want::Follow
        };
        if reply.have != self.have {
            return current && served != Want::Follow;
        }
        let loaded = match reply.result {
            Ok(loaded) => loaded,
            Err(e) => {
                let note = Some(format!("Cannot read the record · {e}"));
                let changed = self.note != note;
                self.note = note;
                return changed;
            }
        };
        if !current && loaded.target.is_some() {
            return false;
        }
        let failed = |n: &String| n.starts_with("Cannot read");
        let mut changed = self.more != loaded.more || served != Want::Follow;
        if self.note.as_ref().is_some_and(failed) {
            self.note = None;
            changed = true;
        }
        self.more = loaded.more;
        match loaded.change {
            Change::None => {}
            Change::Replace => {
                self.lines = loaded.lines;
                self.dropped = None;
                if loaded.target.is_none() {
                    self.following = true;
                }
            }
            Change::Refresh => self.lines = loaded.lines,
            Change::Before => {
                self.lines.splice(0..0, loaded.lines);
            }
            Change::After => self.lines.extend(loaded.lines),
        }
        if loaded.change != Change::None {
            self.have = Some(loaded.range);
            self.trim(&loaded.change);
            self.entries = build(&self.lines);
            let mut cache = self.cache.borrow_mut();
            cache.retain(|key, _| self.entries.binary_search_by_key(key, |e| e.key).is_ok());
            changed = true;
        }
        if let Some(at) = loaded.target {
            self.show(at, &served);
        } else if matches!(served, Want::Find { .. } | Want::User { .. }) {
            self.note = Some(if matches!(served, Want::Find { .. }) {
                "Nothing more that way".into()
            } else {
                "No further message of yours that way".into()
            });
        }
        self.fill();
        changed
    }

    /// Drop lines at the other end of the one that grew.
    fn trim(&mut self, change: &Change) {
        let Some(have) = &mut self.have else { return };
        if have.end - have.start <= WINDOW {
            return;
        }
        match change {
            Change::Before => {
                let limit = have.start + WINDOW;
                let keep = self.lines.partition_point(|l| l.at < limit).max(1);
                if let Some(first) = self.lines.get(keep) {
                    have.end = first.at;
                    self.lines.truncate(keep);
                    self.more = true;
                    self.following = false;
                    self.dropped = Some(End::Last);
                }
            }
            Change::After => {
                let limit = have.end - WINDOW;
                let drop = self.lines.partition_point(|l| l.at < limit);
                if let Some(first) = self.lines.get(drop) {
                    have.start = first.at;
                    self.lines.drain(..drop);
                    self.dropped = Some(End::First);
                }
            }
            _ => {}
        }
    }

    /// Ask for more when the loaded part ends near the screen.
    fn fill(&mut self) {
        let (_, height) = self.size.get();
        let Some(have) = self.have else { return };
        if self.waits() || height == 0 {
            return;
        }
        let height = usize::from(height);
        let (index, skip) = self.top();
        if have.start > 0
            && self.dropped != Some(End::First)
            && self.rows_before(index, height) + skip < height
        {
            self.ask(Want::Older);
        } else if self.more
            && self.dropped != Some(End::Last)
            && !self.following
            && self.rows_from(index, skip, 2 * height) < 2 * height
        {
            self.ask(Want::Newer);
        }
    }

    fn rows_before(&self, index: usize, most: usize) -> usize {
        let mut rows = 0;
        for i in (0..index).rev() {
            rows += self.rows(i).len();
            if rows >= most {
                break;
            }
        }
        rows
    }

    fn rows_from(&self, index: usize, skip: usize, most: usize) -> usize {
        let mut rows = 0;
        for i in index..self.entries.len() {
            rows += self.rows(i).len();
            if rows >= most + skip {
                break;
            }
        }
        rows.saturating_sub(skip)
    }

    /// Move back from a position by rows.
    fn back(&self, mut index: usize, mut skip: usize, mut rows: usize) -> (usize, usize) {
        while rows > skip {
            if index == 0 {
                return (0, 0);
            }
            rows -= skip;
            index -= 1;
            skip = self.rows(index).len();
        }
        skip -= rows;
        (index, skip)
    }

    /// The first entry on screen and the rows of it above the screen.
    fn top(&self) -> (usize, usize) {
        let height = usize::from(self.size.get().1);
        let end = self.entries.len();
        if self.following {
            return self.back(end, 0, height);
        }
        let found = self.entries.partition_point(|e| e.key < self.anchor.0);
        let index = found.min(end.saturating_sub(1));
        let same = self
            .entries
            .get(index)
            .is_some_and(|e| e.key == self.anchor.0);
        let rows = if same { self.rows(index).len() } else { 0 };
        let skip = self.anchor.1.min(rows.saturating_sub(1));
        if self.rows_from(index, skip, height) < height {
            return self.back(end, 0, height);
        }
        (index, skip)
    }

    pub fn scroll(&mut self, delta: i32) {
        let (mut index, mut skip) = self.top();
        if delta < 0 {
            (index, skip) = self.back(index, skip, delta.unsigned_abs() as usize);
            self.following = false;
        } else {
            let height = usize::from(self.size.get().1);
            skip += delta as usize;
            while let Some(rows) = (index < self.entries.len()).then(|| self.rows(index).len())
                && skip >= rows
            {
                skip -= rows;
                index += 1;
            }
            if self.rows_from(index, skip, height + 1) <= height {
                self.following |= !self.more;
                (index, skip) = self.back(self.entries.len(), 0, height);
            }
        }
        if let Some(entry) = self.entries.get(index) {
            self.anchor = (entry.key, skip);
        }
        self.dropped = None;
        self.fill();
    }

    pub fn latest(&mut self) {
        self.note = None;
        if self.more {
            self.ask(Want::Latest);
        }
        self.following = true;
    }

    /// Bring what a search found to the top.
    fn show(&mut self, at: u64, served: &Want) {
        let user = matches!(served, Want::User { .. });
        let index = self.entries.iter().position(|e| {
            (e.key.0 == at || e.result_at == Some(at)) && (!user || matches!(e.body, Body::User(_)))
        });
        self.following = false;
        let Some(index) = index else {
            // The line repeats a message and is not listed. Look further.
            let next = |back: bool| if back { at } else { self.next_line(at) };
            let want = match served.clone() {
                Want::Find { query, back, .. } => Want::Find {
                    from: next(back),
                    query,
                    back,
                },
                Want::User { back, .. } => Want::User {
                    from: next(back),
                    back,
                },
                _ => return,
            };
            self.ask(want);
            return;
        };
        self.note = None;
        let key = self.entries[index].key;
        let mut skip = 0;
        if !user {
            self.hit = Some(at);
            let folds = matches!(
                self.entries[index].body,
                Body::Tool { .. } | Body::Thinking(_)
            );
            if folds && !self.opened(key) {
                self.fold(key);
            }
            let holds = |line: &Line| line.to_string().to_lowercase().contains(&self.query);
            skip = self.rows(index).iter().position(holds).unwrap_or(0);
        }
        self.anchor = (key, skip);
        if user {
            return;
        }
        // A few rows above it say what it belongs to.
        let (index, skip) = self.back(index, skip, 3);
        self.anchor = (self.entries[index].key, skip);
    }

    pub fn find(&mut self, back: bool) {
        if self.query.is_empty() {
            return;
        }
        let Some(have) = self.have else { return };
        self.note = None;
        let (index, _) = self.top();
        let from = match self.hit {
            // Forward starts after the line that shows.
            Some(at) if !back => self.next_line(at),
            Some(at) => at,
            None if self.following && back => have.end,
            None => self.entries.get(index).map_or(have.end, |e| e.key.0),
        };
        let query = self.query.clone();
        self.ask(Want::Find { query, from, back });
    }

    /// Go to the message at a line of the record, which has this text.
    pub fn go(&mut self, at: u64, text: &str) {
        self.note = None;
        self.query = text.to_lowercase();
        self.following = false;
        self.ask(Want::Find {
            query: self.query.clone(),
            from: at,
            back: false,
        });
    }

    fn next_line(&self, at: u64) -> u64 {
        let next = self.lines.partition_point(|l| l.at <= at);
        let end = self.have.map_or(0, |h| h.end);
        self.lines.get(next).map_or(end, |l| l.at)
    }

    pub fn restart(&mut self, query: String) {
        self.query = query;
        self.hit = None;
        self.note = None;
    }

    pub fn user(&mut self, back: bool) {
        self.note = None;
        let (index, skip) = self.top();
        let user = |e: &&Entry| matches!(e.body, Body::User(_));
        let found = if back {
            // From the middle of a message, first go to its start.
            let before = index + usize::from(skip > 0);
            self.entries[..before.min(self.entries.len())]
                .iter()
                .rev()
                .find(user)
        } else {
            let after = self.entries.iter().skip(index + 1);
            after.clone().find(user)
        };
        if let Some(entry) = found {
            self.anchor = (entry.key, 0);
            self.following = false;
            self.fill();
            return;
        }
        let Some(have) = self.have else { return };
        self.ask(Want::User {
            from: if back { have.start } else { have.end },
            back,
        });
    }

    fn opened(&self, key: Key) -> bool {
        self.unfolded != self.toggled.contains(&key)
    }

    pub fn fold(&mut self, key: Key) {
        self.hold();
        if !self.toggled.remove(&key) {
            self.toggled.insert(key);
        }
    }

    pub fn fold_all(&mut self) {
        self.hold();
        self.toggled.clear();
        self.unfolded = !self.unfolded;
    }

    /// Keep the first row where it is while the rows below it change.
    fn hold(&mut self) {
        let (index, skip) = self.top();
        if let Some(entry) = self.entries.get(index)
            && self.rows_from(0, 0, usize::from(self.size.get().1) + 1)
                > usize::from(self.size.get().1)
        {
            self.anchor = (entry.key, skip);
            self.following = false;
        }
    }

    /// An entry, or the one that stands for the turn on screen.
    fn place(&self, key: Option<Key>) -> Option<usize> {
        match key {
            Some(key) => self.entries.iter().position(|e| e.key == key),
            None => {
                let height = usize::from(self.size.get().1);
                let (first, _) = self.top();
                // At the end, the last turn is meant and not what is left of
                // an earlier one above it.
                if self.following {
                    self.entries.len().checked_sub(1)
                } else {
                    let rows = self.rows_from(first, 0, height);
                    (rows > 0).then_some(first)
                }
            }
        }
    }

    /// The text of a turn.
    pub fn turn(&self, key: Option<Key>) -> Result<String, String> {
        let text = self.place(key).and_then(|i| turn(&self.entries, i));
        text.ok_or_else(|| CUT.into())
    }

    /// The turn whose edits an entry belongs to, and one of its files.
    pub fn edits(
        &self,
        key: Option<Key>,
        file: Option<usize>,
        (path, kind): (PathBuf, Kind),
    ) -> Result<(Turn, Option<PathBuf>), String> {
        let turn = self.place(key).and_then(|i| span(&self.entries, i));
        let turn = turn.ok_or(CUT)?;
        let files = self.entries[turn.clone()]
            .iter()
            .find_map(|e| match &e.body {
                Body::Changed(files) => Some(files),
                _ => None,
            });
        let files = files.ok_or("No edits are recorded in this turn")?;
        let file = file
            .and_then(|i| files.get(i))
            .map(|f| f.path.clone().into());
        let at = self.entries[turn.start].key.0;
        Ok((Turn { path, kind, at }, file))
    }

    /// The text of a part, and what to call it.
    pub fn part(&self, key: Key, part: Part) -> Result<(String, &'static str), String> {
        if part == Part::Turn {
            return Ok((self.turn(Some(key))?, "the turn"));
        }
        let entry = self.entries.iter().find(|e| e.key == key);
        let entry = entry.ok_or("This part is not loaded any more")?;
        let found = match (&entry.body, part) {
            (Body::User(text) | Body::Answer(text), Part::Message) => {
                Some((text.to_string(), "the message"))
            }
            (Body::Answer(text), Part::Code(block)) => {
                markdown::code(text, block).map(|code| (code, "the code"))
            }
            (Body::Tool { input, .. }, Part::Input) => Some((input.to_string(), "the input")),
            (Body::Tool { result, .. }, Part::Output) => {
                result.as_ref().map(|r| (r.to_string(), "the output"))
            }
            (Body::Tool { diff, .. }, Part::Edit) => Some((diff.to_string(), "the patch")),
            _ => None,
        };
        found.ok_or_else(|| "Nothing to copy here".into())
    }

    /// What the menu of an entry offers.
    pub fn menu(&self, tab: usize, key: Key) -> Vec<(&'static str, ReadAction)> {
        let Some(index) = self.entries.iter().position(|e| e.key == key) else {
            return vec![];
        };
        let copy = |part| ReadAction::Copy(Some((tab, key, part)));
        let mut items = vec![];
        match &self.entries[index].body {
            Body::User(_) | Body::Answer(_) => items.push(("Copy message", copy(Part::Message))),
            Body::Tool {
                input,
                result,
                diff,
                ..
            } => {
                let fold = if self.opened(key) { "Fold" } else { "Unfold" };
                items.push((fold, ReadAction::Fold(tab, key)));
                if result.as_ref().is_some_and(|r| !r.trim().is_empty()) {
                    items.push(("Copy output", copy(Part::Output)));
                }
                if !diff.is_empty() {
                    items.push(("Copy as patch", copy(Part::Edit)));
                } else if !input.is_empty() {
                    items.push(("Copy input", copy(Part::Input)));
                }
            }
            Body::Thinking(_) => {
                let fold = if self.opened(key) { "Fold" } else { "Unfold" };
                items.push((fold, ReadAction::Fold(tab, key)));
            }
            _ => {}
        }
        if let Some(turn) = span(&self.entries, index) {
            items.push(("Copy turn", copy(Part::Turn)));
            let changed = |e: &Entry| matches!(e.body, Body::Changed(_));
            if self.entries[turn].iter().any(changed) {
                items.push((
                    "Changes of this turn",
                    ReadAction::Edits(Some((tab, key, None))),
                ));
            }
        }
        items
    }

    fn rows(&self, index: usize) -> Rows {
        let entry = &self.entries[index];
        let width = self.size.get().0;
        let now = Some((width, theme::get()));
        let mut cache = self.cache.borrow_mut();
        if self.drawn.get() != now {
            cache.clear();
            self.drawn.set(now);
        }
        let open = self.opened(entry.key);
        if let Some((old, was, rows)) = cache.get(&entry.key)
            && *was == open
            && old == entry
        {
            return rows.clone();
        }
        let rows = Rc::new(lay_out(&entry.body, open, width));
        cache.insert(entry.key, (entry.clone(), open, rows.clone()));
        rows
    }

    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, area: Rect, tab: usize) {
        let p = theme::get();
        if area.height < 2 || area.width < 8 {
            return;
        }
        let body = Rect {
            x: area.x + 1,
            width: area.width - 2,
            height: area.height - 1,
            ..area
        };
        self.size.set((body.width, body.height));
        if self.entries.is_empty() {
            let text = match (&self.note, self.have) {
                (Some(_), _) => "",
                (None, None) => "Reading…",
                (None, Some(_)) if self.waits() => "Reading…",
                (None, Some(_)) => "Nothing said yet",
            };
            row(f, body, 1, text.fg(p.muted));
        } else {
            let (first, mut skip) = self.top();
            let mut y = 0;
            for (i, entry) in self.entries.iter().enumerate().skip(first) {
                if y >= body.height {
                    break;
                }
                let rows = self.rows(i);
                let action =
                    |action: fn(usize, Key) -> ReadAction| Action::Read(action(tab, entry.key));
                for (n, line) in rows.iter().enumerate().skip(skip) {
                    if y >= body.height {
                        break;
                    }
                    let place = strip(body, y);
                    let found = !self.query.is_empty()
                        && line.to_string().to_lowercase().contains(&self.query);
                    if found {
                        paint(f, place, p.selected);
                    }
                    row(f, place, 0, line.clone());
                    layout.add(place, action(ReadAction::Row));
                    match &entry.body {
                        Body::Tool { .. } | Body::Thinking(_) if n == 0 => {
                            layout.add(place, action(ReadAction::Fold));
                        }
                        Body::Changed(_) if n == 0 => {
                            layout.add(place, action(ReadAction::Fold));
                            let edits = ReadAction::Edits(Some((tab, entry.key, None)));
                            let button = cut(place, place.width.saturating_sub(6), 6);
                            layout.button(f, button, "Diff", false, Action::Read(edits));
                        }
                        Body::Changed(files) if n <= files.len() => {
                            let edits = ReadAction::Edits(Some((tab, entry.key, Some(n - 1))));
                            layout.add(place, Action::Read(edits));
                        }
                        _ => {}
                    }
                    let copies = rows.copies.iter().filter(|(at, _)| *at == n);
                    for (_, part) in copies.filter(|_| place.width > 20) {
                        let button = cut(place, place.width - 6, 6);
                        let copy = ReadAction::Copy(Some((tab, entry.key, *part)));
                        layout.button(f, button, "Copy", false, Action::Read(copy));
                    }
                    y += 1;
                }
                skip = 0;
            }
        }
        self.status(f, layout, strip(area, area.height - 1), tab);
    }

    fn status(&self, f: &mut Frame, layout: &mut Layout, line: Rect, tab: usize) {
        let p = theme::get();
        let mut room = line.width - 1;
        if !self.following {
            let title = "↓ Latest";
            let width = title.width() as u16 + 2;
            room = room.saturating_sub(width);
            let action = Action::Read(ReadAction::Latest(tab));
            layout.button(
                f,
                cut(line, line.width - width, width),
                title,
                false,
                action,
            );
        }
        let unknown = self.lines.iter().filter(|l| l.events.is_none()).count();
        let (text, ink) = if let Some(note) = &self.note {
            (note.clone(), p.gold)
        } else if self.searches() {
            ("Searching… Esc stops".into(), p.muted)
        } else if unknown > 0 {
            let s = if unknown == 1 { "" } else { "s" };
            (
                format!("{unknown} record{s} of a kind slc does not know"),
                p.muted,
            )
        } else {
            return;
        };
        row(f, cut(line, 1, room), 0, fit(&plain(&text), room).fg(ink));
    }
}

fn short(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1_000_000 => format!("{:.1}k", count as f64 / 1000.0),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

/// The end of a path says more than its start.
fn tail(path: &str, room: u16) -> String {
    if path.width() <= usize::from(room) {
        return path.into();
    }
    let (mut from, mut used) = (path.len(), 1);
    for (at, c) in path.char_indices().rev() {
        used += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used > usize::from(room) {
            break;
        }
        from = at;
    }
    format!("…{}", &path[from..])
}

fn text(all: &str, style: Style, width: u16, lead: &str) -> Vec<Line<'static>> {
    let lines = all.lines();
    lines
        .flat_map(|line| wrap(vec![(plain(line), style)], width, lead, lead))
        .collect()
}

fn diff(patch: &str, width: u16) -> Vec<Line<'static>> {
    let p = theme::get();
    let mut rows = vec![];
    let names = |line: &str| line.starts_with("diff --git ");
    let several = patch.lines().filter(|line| names(line)).nth(1).is_some();
    // Lines of the text itself have a mark before them.
    for line in patch.lines() {
        if names(line) {
            if several {
                let name = format!(
                    "    {}",
                    tail(&plain(&edits::names(line)), width.saturating_sub(4))
                );
                rows.push(name.fg(p.text).into());
            }
            continue;
        }
        if line.starts_with(|c: char| c.is_ascii_lowercase()) {
            continue;
        }
        let ink = match line.as_bytes().first() {
            Some(b'+') => p.mint,
            Some(b'-') => p.red,
            Some(b'@' | b'*') => p.blue,
            _ => p.muted,
        };
        rows.push(Line::from(
            fit(&format!("    {}", plain(line)), width).fg(ink),
        ));
    }
    rows
}

/// Keep the first rows and say how many follow.
fn limit(mut rows: Vec<Line<'static>>, most: usize) -> Vec<Line<'static>> {
    if rows.len() > most + 1 {
        let rest = rows.len() - most;
        rows.truncate(most);
        rows.push(
            format!("    … {rest} more rows")
                .fg(theme::get().muted)
                .into(),
        );
    }
    rows
}

fn lay_out(body: &Body, open: bool, width: u16) -> Laid {
    let p = theme::get();
    let muted = Style::new().fg(p.muted);
    let mark = if open { "▾ " } else { "▸ " };
    let mut rows = vec![];
    let mut copies = vec![];
    match body {
        Body::User(all) => {
            copies.push((1, Part::Message));
            rows.push(Line::default());
            rows.push("You".fg(p.mint).bold().into());
            let ink = Style::new().fg(p.text);
            for mut line in text(all, ink, width.saturating_sub(2), "") {
                line.spans.insert(0, "▌ ".fg(p.mint));
                rows.push(line);
            }
        }
        Body::Answer(all) => {
            copies.push((0, Part::Message));
            rows.push(Line::default());
            let (lines, starts) = markdown::render(all, width);
            for (block, start) in starts.into_iter().enumerate() {
                let Some(start) = start else { continue };
                // An empty row above has room for the button.
                let above = start > 0 && lines[start - 1].width() == 0;
                copies.push((start + usize::from(!above), Part::Code(block)));
            }
            rows.extend(lines);
        }
        Body::Thinking(all) => {
            rows.push(format!("{mark}Thinking").fg(p.muted).into());
            if open {
                rows.extend(limit(text(all, muted.italic(), width, "    "), TOOL_ROWS));
            }
        }
        Body::Tool {
            name,
            summary,
            input,
            result,
            failed,
            diff: patch,
        } => {
            let state = match (result, failed) {
                (_, true) => "  failed",
                (None, _) => "  …",
                _ => "",
            };
            let head = format!("{mark}{}", plain(name));
            let room = usize::from(width).saturating_sub(head.width() + state.width() + 2);
            rows.push(Line::from(vec![
                Span::from(head).fg(p.blue),
                Span::from(format!("  {}", fit(&plain(summary), room as u16))).fg(p.muted),
                Span::from(state).fg(if *failed { p.red } else { p.muted }),
            ]));
            if open {
                if patch.is_empty() {
                    let ink = Style::new().fg(p.text);
                    rows.extend(limit(text(input, ink, width, "    "), TOOL_ROWS));
                }
                rows.extend(limit(diff(patch, width), TOOL_ROWS));
                if let Some(result) = result.as_ref().filter(|r| !r.trim().is_empty()) {
                    copies.push((rows.len(), Part::Output));
                    rows.push("  Result".fg(p.blue).into());
                    let ink = if *failed {
                        Style::new().fg(p.red)
                    } else {
                        muted
                    };
                    rows.extend(limit(text(result, ink, width, "    "), TOOL_ROWS));
                }
            } else {
                rows.extend(limit(diff(patch, width), DIFF_ROWS));
            }
        }
        Body::Note(all) => rows.extend(text(&format!("── {all} ──"), muted, width, "")),
        Body::Error(all) => rows.extend(text(all, Style::new().fg(p.red), width, "✗ ")),
        Body::Changed(files) => {
            let s = if files.len() == 1 { "" } else { "s" };
            let head = format!("{mark}{} file{s} changed", files.len());
            let added: usize = files.iter().map(|f| f.added).sum();
            let removed: usize = files.iter().map(|f| f.removed).sum();
            let (plus, minus) = (format!("  +{added}"), format!(" −{removed}"));
            let used = head.width() + plus.width() + minus.width() + 2 + 7;
            let name = |path: &str| plain(path.rsplit('/').next().unwrap_or(path));
            let names: Vec<_> = files.iter().take(20).map(|f| name(&f.path)).collect();
            let room = usize::from(width).saturating_sub(used) as u16;
            let names = if open {
                String::new()
            } else {
                names.join(", ")
            };
            rows.push(Line::from(vec![
                Span::from(head).fg(p.blue),
                Span::from(plus).fg(p.mint),
                Span::from(minus).fg(p.red),
                Span::from(format!("  {}", fit(&names, room))).fg(p.muted),
            ]));
            for file in files.iter().filter(|_| open) {
                let count = format!("  +{} −{}", file.added, file.removed);
                let room = usize::from(width).saturating_sub(count.width() + 4) as u16;
                rows.push(Line::from(vec![
                    Span::from(format!("    {}", tail(&plain(&file.path), room))).fg(p.text),
                    Span::from(count).fg(p.muted),
                ]));
            }
        }
        Body::Total { model, read, wrote } => {
            let model = model.as_ref().map(|m| format!("{} · ", plain(m)));
            let line = format!(
                "{}{} tokens read · {} written",
                model.unwrap_or_default(),
                short(*read),
                short(*wrote)
            );
            rows.push(fit(&line, width).fg(p.muted).into());
        }
    }
    Laid {
        lines: rows,
        copies,
    }
}
