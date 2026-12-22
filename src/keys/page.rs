//! The page of keys: every command with the place where its key is heard, and
//! ways to give it another. A choice is saved at once.
use super::{
    Binding, Place, Shortcut, all, choices as own, covering, file::Change, holders, problems,
};
use crate::{
    Action, App, config_dir,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme,
    ui::{ClearOverlay, Layout, cut, inset, keycap, paint, row, strip, wrap},
    widgets::{Edit, List, TextField},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyEventKind, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use std::{cell::Cell, path::PathBuf};
use unicode_width::UnicodeWidthStr;

const CHANGE: usize = 0;
const ADD: usize = 1;
const REMOVE: usize = 2;
const DEFAULT: usize = 3;
const DEFAULTS: usize = 4;
const YES: usize = 5;
/// Rows follow, by their position.
const ROW: usize = 100;
const QUERY: usize = 64;

/// What the next key or answer is for.
enum Mode {
    Find,
    /// The next key goes to the selected command.
    Press {
        add: bool,
    },
    /// The key belongs to others. Move it?
    Move {
        keys: Vec<Binding>,
        from: Vec<Shortcut>,
        text: String,
    },
    /// All commands back to their defaults?
    Reset,
}

pub struct Page {
    query: TextField,
    rows: Vec<Shortcut>,
    list: List,
    mode: Mode,
    /// What the last choice led to, and whether it failed.
    message: Option<(String, bool)>,
    /// How many rows the last frame showed.
    shown: Cell<usize>,
    /// Where the choices are saved.
    pub dir: Option<PathBuf>,
}

impl Page {
    pub fn new() -> Self {
        let mut page = Self {
            query: TextField::default(),
            rows: vec![],
            list: List::default(),
            mode: Mode::Find,
            message: None,
            shown: Cell::new(1),
            // A test names a folder of its own.
            dir: config_dir().filter(|_| !cfg!(test)),
        };
        page.search();
        let problems: Vec<_> = problems().iter().map(ToString::to_string).collect();
        if !problems.is_empty() {
            page.say(problems.join(". "), true);
        }
        page
    }

    pub fn selected(&self) -> Option<Shortcut> {
        self.rows.get(self.list.index).copied()
    }

    /// Every word of the query is in the name, the place, the id or a key.
    fn search(&mut self) {
        let query = self.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let mut rows: Vec<_> = all()
            .filter(|s| {
                let keys = s.keys().unwrap_or_default();
                let text = format!("{} {} {} {keys}", s.name, s.place.name(), s.id).to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .collect();
        // In the order of the table within a place.
        rows.sort_by_key(|s| s.place);
        self.rows = rows;
        self.list.reset(0);
    }

    #[cfg(test)]
    pub fn select(&mut self, id: &str) {
        if let Some(i) = self.rows.iter().position(|s| s.id == id) {
            self.list.select(i);
        }
    }

    fn save(&mut self, changes: Vec<Change>) -> Result<(), String> {
        // The defaults need no entry.
        let changes = changes.into_iter().map(|(id, keys)| {
            let own = super::named(id).map(|s| {
                let mut own = s.bindings.to_vec();
                own.retain(|b| !b.is_fixed());
                own
            });
            let same = keys.as_ref().zip(own.as_ref()).is_some_and(|(a, b)| {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same(b))
            });
            (id, keys.filter(|_| !same))
        });
        super::save(self.dir.as_deref(), changes.collect()).map(super::install)
    }

    fn say(&mut self, text: impl Into<String>, failed: bool) {
        self.message = Some((text.into(), failed));
    }

    /// The keys of a command that can be changed.
    fn own(of: &Shortcut) -> Vec<Binding> {
        let mut keys = of.bindings();
        keys.retain(|b| !b.is_fixed());
        keys
    }

    /// Give the selected command these keys, if nobody else has them.
    fn give(&mut self, keys: Vec<Binding>, back: bool) {
        let Some(shortcut) = self.selected() else {
            return;
        };
        let mut from: Vec<Shortcut> = vec![];
        let mut shared = vec![];
        for key in &keys {
            for other in holders(&shortcut, *key) {
                shared.push(format!("{key} is {} ({})", other.name, other.place.name()));
                if !from.iter().any(|s| s.id == other.id) {
                    from.push(other);
                }
            }
        }
        if !from.is_empty() {
            let text = format!("{}. Move it here?", shared.join(", "));
            self.mode = Mode::Move { keys, from, text };
            return;
        }
        let value = (!back).then(|| keys.clone());
        self.finish(&shortcut, &keys, vec![(shortcut.id, value)]);
    }

    fn finish(&mut self, shortcut: &Shortcut, keys: &[Binding], changes: Vec<Change>) {
        self.mode = Mode::Find;
        if let Err(error) = self.save(changes) {
            self.say(clean(&error), true);
            return;
        }
        let notes = keys.iter().filter_map(|key| about(shortcut, *key));
        let text = match shortcut.keys() {
            Some(keys) => format!("{} is now {keys}. ", shortcut.name),
            None => format!("{} has no key now. ", shortcut.name),
        };
        let text = notes.fold(text, |text, note| text + &note + " ");
        self.say(text.trim_end(), false);
    }

    fn take(&mut self) {
        let Mode::Move { keys, from, .. } = std::mem::replace(&mut self.mode, Mode::Find) else {
            return;
        };
        let Some(shortcut) = self.selected() else {
            return;
        };
        let mut changes: Vec<Change> = from
            .iter()
            .map(|other| {
                let mut left = Self::own(other);
                left.retain(|b| !keys.iter().any(|k| k.same(b)));
                (other.id, Some(left))
            })
            .collect();
        changes.push((shortcut.id, Some(keys.clone())));
        self.finish(&shortcut, &keys, changes);
    }

    fn press(&mut self, key: &KeyEvent, add: bool) {
        let Some(shortcut) = self.selected() else {
            return;
        };
        let binding = shortcut.prepared(Binding::pressed(key));
        if let Some(why) = binding.refused(shortcut.place) {
            // Stay, so that the next key can be another one.
            self.say(why, true);
            return;
        }
        let mut keys = if add { Self::own(&shortcut) } else { vec![] };
        if keys.iter().any(|b| b.same(&binding)) {
            self.mode = Mode::Find;
            self.say(format!("{binding} is already its key"), false);
            return;
        }
        keys.push(binding);
        self.message = None;
        self.give(keys, false);
    }

    fn choose(&mut self, choice: usize) {
        self.message = None;
        let Some(shortcut) = self.selected() else {
            return;
        };
        match choice {
            CHANGE | ADD => self.mode = Mode::Press { add: choice == ADD },
            REMOVE if Self::own(&shortcut).is_empty() => {
                self.say("It has no key that can be removed", false);
            }
            REMOVE => self.finish(&shortcut, &[], vec![(shortcut.id, Some(vec![]))]),
            DEFAULT => {
                let keys = shortcut.bindings.iter().copied();
                self.give(keys.filter(|b| !b.is_fixed()).collect(), true);
            }
            _ => {}
        }
    }

    fn reset(&mut self) {
        self.mode = Mode::Find;
        match super::reset(self.dir.as_deref()) {
            Ok(chosen) => {
                super::install(chosen);
                self.say("Every command has its default keys", false);
            }
            Err(error) => self.say(clean(&error), true),
        }
    }

    fn key(&mut self, k: &KeyEvent) -> bool {
        let cancel = k.code == Key::Esc || Binding::pressed(k).same(&super::ctrl('c'));
        match &self.mode {
            _ if k.kind == KeyEventKind::Release => {}
            Mode::Find if cancel => return true,
            _ if cancel => {
                self.mode = Mode::Find;
                self.message = None;
            }
            // A held key would answer what it just asked.
            Mode::Press { .. } | Mode::Move { .. } | Mode::Reset
                if k.kind == KeyEventKind::Repeat => {}
            Mode::Press { add } => {
                let add = *add;
                self.press(k, add);
            }
            Mode::Move { .. } if k.code == Key::Enter => self.take(),
            Mode::Reset if k.code == Key::Enter => self.reset(),
            Mode::Move { .. } | Mode::Reset => {}
            Mode::Find => self.find(k),
        }
        false
    }

    fn find(&mut self, k: &KeyEvent) {
        for (shortcut, choice) in [
            (own::ADD, ADD),
            (own::REMOVE, REMOVE),
            (own::DEFAULT, DEFAULT),
        ] {
            if shortcut.pressed(k) {
                self.choose(choice);
                return;
            }
        }
        match k.code {
            Key::Enter => self.choose(CHANGE),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                self.message = None;
                self.list.key(k, self.rows.len(), self.shown.get());
            }
            _ => {
                let old = self.query.clone();
                match self.query.key(k) {
                    Ok(Edit::Changed) if self.query.len() > QUERY => self.query = old,
                    Ok(Edit::Changed) => {
                        self.message = None;
                        self.search();
                    }
                    _ => {}
                }
            }
        }
    }

    /// True when the page should close.
    pub fn handle(&mut self, layout: &Layout, event: &Event) -> bool {
        match event {
            Event::Key(k) => return self.key(k),
            Event::Paste(text) if matches!(self.mode, Mode::Find) => {
                self.query.insert_clipped(text, QUERY);
                self.search();
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.list.scroll(-3),
                MouseEventKind::ScrollDown => self.list.scroll(3),
                MouseEventKind::Down(MouseButton::Left) => {
                    return self.click(layout.hit((m.column, m.row).into()));
                }
                _ => {}
            },
            _ => {}
        }
        false
    }

    fn click(&mut self, action: Option<Action>) -> bool {
        match action {
            Some(Action::Cancel) if matches!(self.mode, Mode::Find) => return true,
            Some(Action::Cancel) => {
                self.mode = Mode::Find;
                self.message = None;
            }
            Some(Action::Choice(choice)) if choice >= ROW => {
                let i = (choice - ROW).min(self.rows.len().saturating_sub(1));
                let again = self.list.index == i && matches!(self.mode, Mode::Find);
                self.mode = Mode::Find;
                self.message = None;
                self.list.select(i);
                // The first click selects, as in other lists.
                if again {
                    self.choose(CHANGE);
                }
            }
            Some(Action::Choice(YES)) => match self.mode {
                Mode::Move { .. } => self.take(),
                Mode::Reset => self.reset(),
                _ => {}
            },
            Some(Action::Choice(DEFAULTS)) => {
                self.message = None;
                self.mode = Mode::Reset;
            }
            Some(Action::Choice(choice)) => self.choose(choice),
            _ => {}
        }
        false
    }
}

/// What to know about a key of a command: who may take it before.
fn about(shortcut: &Shortcut, key: Binding) -> Option<String> {
    let mut notes = vec![];
    let covering = covering(shortcut, key);
    if let Some(first) = covering.first() {
        let more = match covering.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        notes.push(format!(
            "{key} stays {} in {}{more}.",
            first.name,
            first.place.name()
        ));
    }
    if let Some(remark) = key.remark() {
        notes.push(format!("{remark}."));
    }
    let terminal = shortcut.id == crate::jump::OPEN.id;
    if terminal && !key.is_function() {
        notes.push("A focused terminal keeps it for its program.".into());
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// Lines of at most `width` cells, cut after `most`.
fn lines(text: &str, width: u16, most: usize) -> Vec<String> {
    let mut lines = wrap(text, usize::from(width).max(1));
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            *last = format!(
                "{}…",
                last.chars()
                    .take(usize::from(width) - 1)
                    .collect::<String>()
            );
        }
    }
    lines
}

impl Page {
    fn note(&self) -> (String, ratatui::style::Color) {
        let p = theme::get();
        let selected = self.selected();
        let name = selected.map_or("", |s| s.name);
        if let Some((text, true)) = &self.message {
            return (text.clone(), p.red);
        }
        match &self.mode {
            Mode::Press { add } => {
                let what = if *add { "another key" } else { "the new key" };
                let text = format!(
                    "Press {what} for “{name}”. If nothing happens, the terminal or the desktop took it."
                );
                return (text, p.gold);
            }
            Mode::Move { text, .. } => return (text.clone(), p.gold),
            Mode::Reset => {
                return (
                    "Put all commands back to their default keys?".into(),
                    p.gold,
                );
            }
            Mode::Find => {}
        }
        if let Some((text, _)) = &self.message {
            return (text.clone(), p.mint);
        }
        let Some(s) = selected else {
            return ("Nothing matches".into(), p.muted);
        };
        if let Some(problem) = problems().iter().find(|p| p.id == s.id) {
            return (problem.to_string(), p.red);
        }
        let mut text = s.id.to_owned();
        let fixed: Vec<_> = s.fixed().map(|b| b.to_string()).collect();
        if !fixed.is_empty() {
            text += &format!(" · {} cannot be changed", fixed.join(" / "));
        }
        if s.is_changed() {
            let keys: Vec<_> = s.bindings.iter().map(ToString::to_string).collect();
            let keys = if keys.is_empty() {
                "none".into()
            } else {
                keys.join(" / ")
            };
            text += &format!(" · default {keys}");
        }
        for key in Self::own(&s) {
            if let Some(note) = about(&s, key) {
                text += &format!(" · {note}");
            }
        }
        (text, p.muted)
    }

    pub fn paint(&self, f: &mut Frame, layout: &mut Layout) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(84), a.height.min(34));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        f.render_widget(
            Block::bordered()
                .border_style(Style::new().fg(p.mint))
                .bg(p.side),
            outer,
        );
        let r = inset(outer, 2, 1);
        let find = matches!(self.mode, Mode::Find);
        row(f, r, 0, "Keys".fg(p.mint).bold());
        let head = strip(r, 0);
        layout.button(f, cut(head, r.width - 3, 3), "×", false, Action::Cancel);
        let all = cut(head, r.width - 17, 14);
        layout.button(f, all, "All defaults", false, Action::Choice(DEFAULTS));
        let field = strip(r, 1);
        paint(f, field, p.base);
        if self.query.is_empty() {
            row(
                f,
                cut(field, 1, r.width),
                0,
                "Type a command or a key".fg(p.muted),
            );
        }
        self.query.draw(f, inset(field, 1, 0), find, p.text);

        let (note, ink) = self.note();
        let most = if r.height >= 14 { 3 } else { 2 };
        let foot = r.height - 1 - most;
        for (i, line) in lines(&note, r.width, most.into()).into_iter().enumerate() {
            row(f, r, foot + i as u16, line.fg(ink));
        }
        self.rows(f, layout, Rect::new(r.x, r.y + 2, r.width, foot - 2));
        self.buttons(f, layout, strip(r, r.height - 1));
    }

    fn rows(&self, f: &mut Frame, layout: &mut Layout, area: Rect) {
        let p = theme::get();
        // A heading stands before the first command of each place.
        let mut lines = vec![];
        let mut place: Option<Place> = None;
        let mut selected = 0;
        for (i, s) in self.rows.iter().enumerate() {
            if place != Some(s.place) {
                place = Some(s.place);
                lines.push(None);
            }
            if i == self.list.index {
                selected = lines.len();
            }
            lines.push(Some(i));
        }
        let room = usize::from(area.height);
        self.shown.set(room.max(1));
        let mut first = self.list.first_of(lines.len(), room, selected);
        // The selected row keeps its heading above it.
        if room > 1 && first > 0 && selected == first && lines[first - 1].is_none() {
            first -= 1;
        }
        for (y, line) in lines.iter().enumerate().skip(first).take(room) {
            let at = strip(area, (y - first) as u16);
            let Some(i) = *line else {
                let next = lines.get(y + 1).copied().flatten();
                let name = next.map_or("", |i| self.rows[i].place.name());
                row(f, at, 0, name.fg(p.blue).bold());
                continue;
            };
            let s = self.rows[i];
            let here = i == self.list.index;
            if here {
                paint(f, at, p.selected);
            }
            let keys = s.bindings();
            let mut end = at.width;
            for key in keys.iter().rev() {
                let text = key.to_string();
                let width = text.width() as u16;
                if end < width + 12 {
                    break;
                }
                end -= width;
                let ink = if key.is_fixed() {
                    text.fg(p.muted)
                } else {
                    keycap(&text)
                };
                row(f, cut(at, end, width), 0, ink);
                end -= 1;
            }
            let mark = if here { "› " } else { "  " };
            let changed = if s.is_changed() { " •" } else { "" };
            let room = end.saturating_sub(4);
            let name = crate::tree::fit(s.name, room);
            let ink = if here { p.mint } else { p.text };
            let name = Line::from(vec![mark.fg(p.mint), name.fg(ink), changed.fg(p.gold)]);
            row(f, cut(at, 0, end), 0, name);
            layout.add(at, Action::Choice(ROW + i));
        }
    }

    fn buttons(&self, f: &mut Frame, layout: &mut Layout, bar: Rect) {
        let wide = bar.width >= 76;
        let answer = match self.mode {
            Mode::Find => {
                let buttons = [
                    ("Esc".into(), "Back", Action::Cancel),
                    (own::DEFAULT.key(), "Default", Action::Choice(DEFAULT)),
                    (own::REMOVE.key(), "Remove", Action::Choice(REMOVE)),
                    (own::ADD.key(), "Add", Action::Choice(ADD)),
                    ("Enter".into(), "Change", Action::Choice(CHANGE)),
                ];
                let mut x = 0;
                for (key, name, action) in buttons {
                    let key = if wide { key.as_str() } else { "" };
                    let extra = if key.is_empty() { 2 } else { key.width() + 5 };
                    let width = (name.width() + extra) as u16;
                    let main = action == Action::Choice(CHANGE);
                    if main {
                        x = bar.width.saturating_sub(width);
                    }
                    if x + width <= bar.width {
                        layout.shortcut(f, cut(bar, x, width), key, name, main, action);
                    }
                    x += width;
                }
                return;
            }
            Mode::Press { .. } => None,
            Mode::Move { .. } => Some("Move it here"),
            Mode::Reset => Some("Put back"),
        };
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        if let Some(name) = answer {
            let width = name.width() as u16 + 10;
            let area = cut(bar, bar.width.saturating_sub(width), width);
            layout.shortcut(f, area, "Enter", name, true, Action::Choice(YES));
        }
    }
}

impl Overlay for Page {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        self.paint(f, layout);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        Ok(if self.handle(&app.layout, &event) {
            Flow::Close
        } else {
            Flow::Stay
        })
    }

    fn outlives_session(&self) -> bool {
        true
    }
}
