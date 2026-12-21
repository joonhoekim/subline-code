//! Lead decisions across the workbench's projects. No action uses terminal input.
mod changes;
mod compose;
#[cfg(test)]
mod tests;
mod view;

use crate::{App, Worktree, sessions::clean, tasks, viewport::Viewport};
use anyhow::{Result, ensure};
use compose::{Compose, Outcome};
use crossterm::event::{Event, KeyCode as Key, KeyEventKind, MouseButton, MouseEventKind};
use std::{cell::Cell, collections::HashSet, path::PathBuf, sync::mpsc, thread};
use subline_core::{InboxItem as Item, InboxKind as Kind, Store, random_key};
pub use view::Layout;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Id {
    Question(i64),
    Review(i64),
    Delivery(i64),
}

fn id(item: &Item) -> Id {
    match item.kind {
        Kind::Question { id, .. } => Id::Question(id),
        Kind::Review { .. } => Id::Review(item.run),
        Kind::Undelivered { id, .. } => Id::Delivery(id),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Open(usize),
    Back,
    Reply,
    Accept,
    Revise,
    Diff,
    Browser,
    ConfirmBrowser,
}

enum Browser {
    Confirm { shown: Cell<bool> },
    Opening(mpsc::Receiver<Saved>),
    Finished(Saved),
}

struct Draft {
    action: Action,
    editor: Compose,
    opening_key: Option<Key>,
}

struct Detail {
    item: Item,
    top: usize,
    draft: Option<Draft>,
    changes: Option<changes::Changes>,
    browser: Option<Browser>,
}

impl Detail {
    fn preview(&self) -> Option<(&str, &str, bool)> {
        match &self.item.kind {
            Kind::Review {
                preview: Some(url),
                tab,
                ..
            } => Some((
                url,
                subline_core::validate_preview(url).ok()?,
                tab.is_some(),
            )),
            _ => None,
        }
    }
}

type Saved = std::result::Result<(), String>;

#[derive(Default)]
pub struct Inbox {
    pub open: bool,
    pub refresh: bool,
    generation: u64,
    loaded: bool,
    items: Vec<Item>,
    seen: HashSet<Id>,
    index: usize,
    viewport: Viewport,
    detail: Option<Detail>,
    error: Option<String>,
    notice: Option<String>,
    saving: Option<mpsc::Receiver<Saved>>,
}

pub struct Query {
    roots: Vec<PathBuf>,
    generation: u64,
}

pub struct Snapshot(Query, std::result::Result<Vec<Item>, String>);

impl Query {
    pub fn new(app: &App) -> Option<Self> {
        (!tasks::is_member() && app.inbox.saving.is_none()).then(|| Self {
            roots: app.roots.clone(),
            generation: app.inbox.generation,
        })
    }

    pub fn read(self) -> Snapshot {
        let read = || -> Result<_> {
            let Some(store) = Store::reader(&tasks::state_dir()?)? else {
                return Ok(vec![]);
            };
            store.inbox(Some(&self.roots))
        };
        let result = read().map_err(|e| clean(&e.to_string()));
        Snapshot(self, result)
    }
}

impl Snapshot {
    pub fn apply(self, app: &mut App) -> bool {
        let inbox = &mut app.inbox;
        if self.0.roots != app.roots || self.0.generation != inbox.generation {
            inbox.refresh = true;
            return false;
        }
        inbox.refresh = false;
        let changed = !inbox.loaded;
        inbox.loaded = true;
        match self.1 {
            Err(error) => {
                let old = inbox.error.replace(error);
                changed || old != inbox.error
            }
            Ok(items) => {
                let recovered = inbox.error.take().is_some();
                if items == inbox.items {
                    return changed || recovered;
                }
                inbox.replace(items);
                true
            }
        }
    }
}

impl Inbox {
    pub fn restrict(&mut self, roots: &[PathBuf]) {
        self.generation += 1;
        self.refresh = true;
        let rows = std::mem::take(&mut self.items);
        let selected = rows.get(self.index).map(id);
        self.replace_rows(
            rows.into_iter()
                .filter(|item| roots.contains(&item.root))
                .collect(),
            selected,
        );
        if self
            .detail
            .as_ref()
            .is_some_and(|d| !roots.contains(&d.item.root) && d.draft.is_none())
        {
            self.detail = None;
        }
    }

    pub fn show(&mut self) -> Result<(), String> {
        if tasks::is_member() {
            return Err("Inbox is only available to the lead".into());
        }
        self.open = true;
        self.refresh = true;
        self.viewport.follow();
        self.notice = None;
        Ok(())
    }

    fn replace(&mut self, items: Vec<Item>) {
        let selected = self.items.get(self.index).map(id);
        self.replace_rows(items, selected);
    }

    fn replace_rows(&mut self, items: Vec<Item>, selected: Option<Id>) {
        self.index = items
            .iter()
            .position(|i| Some(id(i)) == selected)
            .unwrap_or_else(|| self.index.min(items.len().saturating_sub(1)));
        let present: HashSet<_> = items.iter().map(id).collect();
        self.seen.retain(|k| present.contains(k));
        self.items = items;
    }

    pub fn poll(&mut self) -> bool {
        if let Some(d) = &mut self.detail
            && let Some(Browser::Opening(rx)) = &d.browser
        {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => Err("Browser launch interrupted".into()),
            };
            d.browser = Some(Browser::Finished(result));
            return true;
        }
        if let Some(changes) = self.detail.as_mut().and_then(|d| d.changes.as_mut()) {
            return changes.poll();
        }
        let Some(rx) = &self.saving else { return false };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Save interrupted. Check the task before retrying.".into())
            }
        };
        self.saving = None;
        self.generation += 1;
        self.refresh = true;
        match result {
            Err(e) => self.notice = Some(e),
            Ok(()) => {
                let detail = self.detail.take().expect("saving a decision");
                let message = match detail.draft.unwrap().action {
                    Action::Reply => "Answered",
                    Action::Accept => "Accepted",
                    _ => "Changes requested · previous process may still be running",
                };
                self.notice = Some(format!(
                    "T{} R{}  {message}",
                    detail.item.task, detail.item.run
                ));
                self.items.retain(|i| id(i) != id(&detail.item));
                self.seen.remove(&id(&detail.item));
                self.index = self.index.min(self.items.len().saturating_sub(1));
                self.viewport.follow();
            }
        }
        true
    }

    fn current(&self, item: &Item) -> bool {
        self.error.is_none() && self.items.contains(item)
    }

    fn submit(&mut self, text: String, trees: &[Worktree]) {
        let detail = self.detail.as_ref().unwrap();
        let item = &detail.item;
        if !self.current(item) || !trees.iter().any(|w| w.tree.root == item.root) {
            self.notice = Some("No longer current. Draft kept.".into());
            return;
        }
        let item = item.clone();
        let action = detail.draft.as_ref().unwrap().action;
        let (tx, rx) = mpsc::channel();
        self.saving = Some(rx);
        self.notice = None;
        thread::spawn(move || {
            let result = save(&item, action, &text).map_err(|e| clean(&e.to_string()));
            let _ = tx.send(result);
        });
    }

    fn act(&mut self, action: Action, trees: &[Worktree]) {
        self.notice = None;
        if action == Action::Back {
            if self.detail.take().is_none() {
                self.open = false;
            }
            self.viewport.follow();
            return;
        }
        if let Action::Open(i) = action {
            let Some(item) = self.items.get(i) else {
                return;
            };
            self.index = i;
            self.seen.insert(id(item));
            self.detail = Some(Detail {
                item: item.clone(),
                top: 0,
                draft: None,
                changes: None,
                browser: None,
            });
            return;
        }
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        let item = &detail.item;
        let Some(w) = trees.iter().find(|w| w.tree.root == item.root) else {
            self.notice = Some("Worktree no longer listed".into());
            return;
        };
        if !self.current(item) {
            return;
        }
        let title = match (action, &item.kind) {
            (Action::Reply, Kind::Question { id, .. }) => format!("Reply to Q{id}"),
            (Action::Accept, Kind::Review { .. }) => format!("Accept R{}", item.run),
            (Action::Revise, Kind::Review { .. }) => format!("Request changes to R{}", item.run),
            (Action::Diff, Kind::Review { .. }) => {
                let changes = changes::Changes::new(item.root.clone(), w.git_children(trees));
                self.detail.as_mut().unwrap().changes = Some(changes);
                return;
            }
            (Action::Browser, _) if detail.preview().is_some() => {
                self.detail.as_mut().unwrap().browser = Some(Browser::Confirm {
                    shown: Cell::new(false),
                });
                return;
            }
            _ => return,
        };
        self.detail.as_mut().unwrap().draft = Some(Draft {
            action,
            editor: Compose::new(title),
            opening_key: None,
        });
    }

    fn browser_event(
        &mut self,
        event: Event,
        layout: &Layout,
        trees: &[Worktree],
        open: fn(&Item) -> Result<()>,
    ) {
        let action = match event {
            Event::Key(k) if k.kind == KeyEventKind::Press && k.modifiers.is_empty() => {
                match k.code {
                    Key::Esc => Action::Back,
                    Key::Char('o') => Action::ConfirmBrowser,
                    _ => return,
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                let Some(action) = layout.hit(m.column, m.row) else {
                    return;
                };
                action
            }
            _ => return,
        };
        let d = self.detail.as_mut().unwrap();
        if matches!(d.browser, Some(Browser::Opening(_))) {
            return;
        }
        if action == Action::Back {
            d.browser = None;
            return;
        }
        let Some(Browser::Confirm { shown }) = &d.browser else {
            return;
        };
        if action != Action::ConfirmBrowser || !layout.ready || !shown.get() {
            return;
        }
        if self.error.is_some()
            || !self.items.contains(&d.item)
            || !trees.iter().any(|w| w.tree.root == d.item.root)
        {
            d.browser = Some(Browser::Finished(Err(
                "Review or worktree unavailable".into()
            )));
            return;
        }
        let item = d.item.clone();
        let (tx, rx) = mpsc::channel();
        d.browser = Some(Browser::Opening(rx));
        thread::spawn(move || {
            let _ = tx.send(open(&item).map_err(|e| clean(&e.to_string())));
        });
    }

    pub fn handle(&mut self, event: Event, layout: &Layout, trees: &[Worktree]) {
        if self.saving.is_some() {
            return;
        }
        let key = match &event {
            Event::Key(k) => Some(k.code),
            _ => None,
        };
        if !layout.ready
            && (key != Some(Key::Esc) || self.detail.as_ref().is_some_and(|d| d.draft.is_some()))
        {
            return;
        }
        let page = layout.page.max(1) as i32;
        if let Some(detail) = &mut self.detail {
            if detail.browser.is_some() {
                self.browser_event(event, layout, trees, tasks::open_preview);
                return;
            }
            if let Some(changes) = &mut detail.changes {
                if changes.handle(event) {
                    detail.changes = None;
                }
                return;
            }
            if let Some(draft) = &mut detail.draft {
                let scroll = match &event {
                    Event::Key(k) if k.code == Key::PageUp => -page,
                    Event::Key(k) if k.code == Key::PageDown => page,
                    Event::Mouse(m) if layout.body.contains((m.column, m.row).into()) => {
                        match m.kind {
                            MouseEventKind::ScrollUp => -3,
                            MouseEventKind::ScrollDown => 3,
                            _ => 0,
                        }
                    }
                    _ => 0,
                };
                if scroll != 0 {
                    layout.scroll(&mut detail.top, scroll);
                    return;
                }
                if let Event::Key(k) = &event
                    && k.kind == KeyEventKind::Repeat
                    && Some(k.code) == draft.opening_key
                {
                    return;
                }
                draft.opening_key = None;
                let current = self.error.is_none() && self.items.contains(&detail.item);
                match draft.editor.handle(event, current) {
                    Outcome::Cancel => {
                        detail.draft = None;
                        self.notice = None;
                    }
                    Outcome::Submit(text) => self.submit(text, trees),
                    Outcome::Stay => (),
                }
                return;
            }
        }
        let delta = match event {
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(action) = layout.hit(m.column, m.row) {
                        self.act(action, trees);
                    }
                    return;
                }
                MouseEventKind::ScrollUp => -3,
                MouseEventKind::ScrollDown => 3,
                _ => return,
            },
            Event::Key(k) => match k.code {
                Key::Up | Key::Char('k') => -1,
                Key::Down | Key::Char('j') => 1,
                Key::PageUp => -page,
                Key::PageDown => page,
                Key::Home => -i32::MAX,
                Key::End => i32::MAX,
                key => {
                    let action = match key {
                        Key::Esc | Key::Char('q') => Action::Back,
                        Key::Enter if self.detail.is_none() => {
                            Action::Open(layout.visible_index(self.index))
                        }
                        Key::Char('r') => Action::Reply,
                        Key::Char('a') => Action::Accept,
                        Key::Char('x') => Action::Revise,
                        Key::Char('d') => Action::Diff,
                        Key::Char('b')
                            if k.kind == KeyEventKind::Press && k.modifiers.is_empty() =>
                        {
                            Action::Browser
                        }
                        _ => return,
                    };
                    self.act(action, trees);
                    if let Some(draft) = self.detail.as_mut().and_then(|d| d.draft.as_mut()) {
                        draft.opening_key = Some(key);
                    }
                    return;
                }
            },
            _ => return,
        };
        if let Some(d) = &mut self.detail {
            layout.scroll(&mut d.top, delta);
        } else if matches!(event, Event::Mouse(_)) {
            self.viewport.scroll(delta);
        } else {
            self.viewport.follow();
            self.index = layout
                .visible_index(self.index)
                .saturating_add_signed(delta as isize)
                .min(self.items.len().saturating_sub(1));
        }
    }
}

fn save(item: &Item, action: Action, text: &str) -> Result<()> {
    ensure!(!tasks::is_member(), "Inbox is only available to the lead");
    let mut store = Store::open(&tasks::state_dir()?)?;
    let key = random_key()?;
    match (action, &item.kind) {
        (Action::Reply, Kind::Question { id, .. }) => store.reply(*id, text, &key)?,
        (Action::Accept | Action::Revise, Kind::Review { .. }) => {
            store.decide(item.run, action == Action::Accept, text, &key)?
        }
        _ => anyhow::bail!("Invalid inbox action"),
    };
    Ok(())
}
