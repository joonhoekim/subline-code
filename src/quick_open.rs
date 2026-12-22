//! Open a file by a part of its name, by its path, or by a line of compiler
//! output.
mod index;
mod target;

use crate::keys::open_file;
use crate::{
    Action, App, Page,
    overlay::{Flow, Overlay},
    theme,
    ui::{self, ClearOverlay, Layout, cut, inset, row, strip},
    widgets::{Edit, List, Query, TextField, highlight},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use index::{Found, Index};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use std::path::PathBuf;
use target::Target;
use unicode_width::UnicodeWidthStr;

const QUERY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Row(usize),
    Ignored,
    Close,
}

pub struct Dialog {
    root: PathBuf,
    recent: Vec<PathBuf>,
    query: TextField,
    number: u64,
    ignored: bool,
    index: Index,
    found: Found,
    list: List,
    /// The user moved to a row, so it stays selected as others arrive.
    chosen: bool,
    /// Enter came before the answer to the query.
    enter: bool,
}

impl Dialog {
    pub fn open(app: &App) -> Self {
        let w = app.current();
        let root = w.files.root().to_owned();
        let recent = recent(w, &root);
        Self {
            index: Index::start(root.clone(), recent.clone(), false),
            root,
            recent,
            query: TextField::default(),
            number: 0,
            ignored: false,
            found: Found {
                listing: true,
                ..Default::default()
            },
            list: List::default(),
            chosen: false,
            enter: false,
        }
    }

    /// With a query typed elsewhere.
    pub fn asking(app: &App, query: &str) -> Self {
        let mut dialog = Self::open(app);
        dialog.query.insert_clipped(query, QUERY);
        dialog.search();
        dialog
    }

    #[cfg(test)]
    pub fn query(&self) -> &str {
        &self.query
    }

    fn search(&mut self) {
        self.number += 1;
        self.chosen = false;
        self.enter = false;
        self.index.search(self.number, &self.query);
    }

    fn toggle_ignored(&mut self) {
        self.ignored = !self.ignored;
        self.index = Index::start(self.root.clone(), self.recent.clone(), self.ignored);
        self.search();
    }

    fn enter(&mut self) -> Flow {
        if self.found.query != self.number {
            self.enter = true;
            return Flow::Stay;
        }
        let Some(row) = self.found.rows.get(self.list.index) else {
            // The list can still bring it.
            self.enter = self.found.listing;
            return Flow::Stay;
        };
        let (path, place) = (self.root.join(&row.path), self.found.place);
        Flow::then(move |app| {
            app.open_file(&path, place)?;
            Ok(true)
        })
    }

    fn install(&mut self, found: Found) {
        let index = self
            .chosen
            .then(|| self.found.rows.get(self.list.index))
            .flatten()
            .and_then(|old| found.rows.iter().position(|new| new.path == old.path));
        self.found = found;
        match index {
            Some(index) if index == self.list.index => {}
            Some(index) => self.list.select(index),
            None => self.list.reset(0),
        }
    }

    fn key(&mut self, key: &crossterm::event::KeyEvent) -> Flow {
        match key.code {
            Key::Esc => return Flow::Close,
            Key::Enter => return self.enter(),
            _ if open_file::IGNORED.pressed(key) => self.toggle_ignored(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                self.list.key(key, self.found.rows.len(), 8);
                self.chosen = true;
            }
            _ if key.modifiers.contains(KeyModifiers::ALT) => {}
            _ => {
                let old = self.query.clone();
                if self.query.key(key) == Ok(Edit::Changed) {
                    if self.query.len() > QUERY {
                        self.query = old;
                    } else {
                        self.search();
                    }
                }
            }
        }
        Flow::Stay
    }

    fn status(&self) -> String {
        let f = &self.found;
        if let Some(error) = &f.error {
            return error.clone();
        }
        let files = count(f.files);
        if f.listing {
            format!("{files} files so far…")
        } else if f.more {
            format!("First {files} files")
        } else {
            format!("{} of {files}", count(f.matches))
        }
    }
}

fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(c);
    }
    text
}

/// Files shown lately in this window, then the other open ones. The file on
/// screen comes last, because the user is already there.
fn recent(w: &crate::Worktree, root: &std::path::Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = vec![];
    let open = w.tabs.iter().filter_map(|tab| match &tab.page {
        Page::File(path) => Some(path),
        _ => None,
    });
    for path in w.recent.iter().chain(open) {
        if let Ok(path) = path.strip_prefix(root)
            && !paths.iter().any(|p| p == path)
        {
            paths.push(path.into());
        }
    }
    if let Some(Page::File(path)) = w.page()
        && let Ok(path) = path.strip_prefix(root)
        && let Some(i) = paths.iter().position(|p| p == path)
    {
        let path = paths.remove(i);
        paths.push(path);
    }
    paths
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        layout.targets.clear();
        let p = theme::get();
        let a = f.area();
        let (width, height) = (a.width.min(90), a.height.min(24));
        let dialog = Rect::new(a.x + (a.width - width) / 2, a.y, width, height);
        f.render_widget(ClearOverlay, dialog);
        let block = Block::bordered()
            .title(" Open file ")
            .border_style(Style::new().fg(p.mint));
        f.render_widget(block.bg(p.side), dialog);
        let r = inset(dialog, 2, 1);
        row(f, r, 0, "⌕".fg(p.mint));
        let field = cut(strip(r, 0), 2, r.width);
        if self.query.is_empty() {
            let hint = cut(field, 1, field.width);
            row(f, hint, 0, "Name, path or path:line".fg(p.muted));
        }
        self.query.draw(f, field, true, p.text);

        let list = Rect::new(r.x, r.y + 1, r.width, r.height - 2);
        let rows = &self.found.rows;
        if rows.is_empty() && !self.found.listing && self.found.query == self.number {
            row(f, list, 0, "  No matches".fg(p.muted));
        }
        let target = Target::parse(&self.query).path;
        let target = target.trim_start_matches("./");
        let inside = std::path::Path::new(target)
            .strip_prefix(&self.root)
            .map_or(target.into(), |rest| rest.to_string_lossy());
        let query = Query::new(&inside);
        let first = self.list.first(rows.len(), list.height.into());
        for (i, line) in (first..rows.len()).zip(list.rows()) {
            let selected = i == self.list.index;
            if selected {
                ui::paint(f, line, p.selected);
            }
            let ink = if selected { p.mint } else { p.text };
            let mut spans = vec![(if selected { "› " } else { "  " }).fg(p.mint)];
            spans.extend(highlight(
                &rows[i].text,
                &query,
                usize::from(line.width.saturating_sub(2)),
                Style::new().fg(ink),
                Style::new().fg(p.gold).bold(),
            ));
            f.render_widget(Line::from(spans), line);
            layout.add(line, Action::QuickOpen(Choice::Row(i)));
        }

        let bar = strip(r, r.height - 1);
        let key = if app.show_keys() {
            open_file::IGNORED.key()
        } else {
            String::new()
        };
        let label = if self.ignored {
            "✓ Ignored files"
        } else {
            "Ignored files"
        };
        let left = if key.is_empty() {
            17
        } else {
            20 + key.width() as u16
        };
        layout.shortcut(
            f,
            cut(bar, 0, left),
            &key,
            label,
            self.ignored,
            Action::QuickOpen(Choice::Ignored),
        );
        let close = cut(bar, bar.width - 7, 7);
        layout.button(f, close, "Close", false, Action::QuickOpen(Choice::Close));
        let ink = if self.found.error.is_some() {
            p.red
        } else {
            p.muted
        };
        let status = cut(bar, left + 1, bar.width.saturating_sub(left + 9));
        row(f, status, 0, self.status().fg(ink));
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        match event {
            Event::Key(key) => return Ok(self.key(&key)),
            Event::Paste(text) => {
                self.query.insert_clipped(Target::line(&text).trim(), QUERY);
                self.search();
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.list.scroll(-3),
                MouseEventKind::ScrollDown => self.list.scroll(3),
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::QuickOpen(Choice::Row(i))) if i < self.found.rows.len() => {
                            self.list.select(i);
                            self.chosen = true;
                            // The rows on screen are the ones the user chose from.
                            self.number = self.found.query;
                            return Ok(self.enter());
                        }
                        Some(Action::QuickOpen(Choice::Ignored)) => self.toggle_ignored(),
                        Some(Action::QuickOpen(Choice::Close)) => return Ok(Flow::Close),
                        _ => {}
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let found = self.index.take()?;
        // An answer to an older query would flash rows that are about to go.
        if found.query != self.number {
            return None;
        }
        self.install(found);
        Some(if self.enter { self.enter() } else { Flow::Stay })
    }

    fn waits(&self) -> bool {
        self.found.listing || self.found.query != self.number
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
