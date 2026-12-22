//! Choose which sessions from before to open again.
use super::{Entry, Key, dismiss, screen};
use crate::keys::before;
use crate::tasks::observe::now;
use crate::{
    Action, App,
    agents::{catalog, options::NEVER},
    app::BeforeAction,
    overlay::{Flow, Overlay},
    sessions::{Session, clean},
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, label, paint, row, strip},
    widgets::{Confirm, List},
};
use crossterm::event::{
    Event, KeyCode as KeyPress, KeyModifiers as Mod, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, BorderType},
};
use std::{cell::Cell, path::PathBuf, sync::mpsc};
use unicode_width::UnicodeWidthStr;

pub struct Dialog {
    root: PathBuf,
    entries: Vec<Entry>,
    /// What each would run, or why it cannot open. None while it is looked up.
    plans: Vec<Option<Result<String, String>>>,
    chosen: Vec<bool>,
    list: List,
    look: Option<mpsc::Receiver<Vec<Result<String, String>>>>,
}

fn frame(f: &mut Frame) -> Rect {
    let p = theme::get();
    let a = f.area();
    let (w, h) = (a.width.min(78), a.height.min(22));
    let area = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, area);
    f.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(p.rule))
            .bg(p.side),
        area,
    );
    inset(area, 2, 1)
}

fn ago(seen: u64) -> String {
    match now().saturating_sub(seen) / 60 {
        0 => "just now".into(),
        m @ 1..60 => format!("{m}m ago"),
        m @ 60..1440 => format!("{}h ago", m / 60),
        m => format!("{}d ago", m / 1440),
    }
}

impl Dialog {
    pub fn open(root: PathBuf, entries: Vec<Entry>, running: Vec<Session>) -> Self {
        let (tx, rx) = mpsc::channel();
        let look = entries.clone();
        std::thread::spawn(move || {
            let (agents, _) = catalog::all();
            let stores = crate::project_settings::Stores::user();
            let plans = look
                .iter()
                .map(|e| e.plan(&agents, &running, &stores).map(|p| p.note));
            let _ = tx.send(plans.collect());
        });
        let mut dialog = Self::with(root, entries);
        dialog.look = Some(rx);
        dialog
    }

    pub(super) fn with(root: PathBuf, entries: Vec<Entry>) -> Self {
        Self {
            root,
            plans: vec![None; entries.len()],
            chosen: vec![false; entries.len()],
            list: List::default(),
            entries,
            look: None,
        }
    }

    /// Everything that can open starts out chosen.
    pub(super) fn planned(&mut self, plans: Vec<Result<String, String>>) {
        self.chosen = plans.iter().map(Result::is_ok).collect();
        self.plans = plans.into_iter().map(Some).collect();
    }

    fn toggle(&mut self, i: usize) {
        if matches!(self.plans.get(i), Some(Some(Ok(_)))) {
            self.chosen[i] = !self.chosen[i];
        }
    }

    fn keys(&self) -> Vec<Key> {
        let pairs = self.entries.iter().zip(&self.chosen);
        pairs
            .filter(|(_, c)| **c)
            .map(|(e, _)| e.key.clone())
            .collect()
    }

    fn submit(&self) -> Result<Flow, String> {
        let keys = self.keys();
        if keys.is_empty() {
            return Err(if self.look.is_some() {
                "Still checking what can open"
            } else {
                "Select a session first"
            }
            .into());
        }
        let root = self.root.clone();
        Ok(Flow::then(move |app| {
            app.reopen(root, keys);
            Ok(true)
        }))
    }

    /// The question names what is lost: the list, and the saved screens.
    fn dismiss(&self) -> Flow {
        let entries = self.entries.clone();
        let root = self.root.clone();
        Flow::then(move |app| {
            let keys: Vec<_> = entries.iter().map(|e| e.key.clone()).collect();
            app.overlay.open(Confirm {
                title: format!("Forget {} from before?", count(entries.len())),
                note: "Their saved screens are deleted. Conversations and files stay.".into(),
                items: entries.iter().map(|e| clean(&e.name)).collect(),
                button: "Forget",
                run: Box::new(move |app| {
                    dismiss(&keys)?;
                    app.before
                        .entries
                        .retain(|e| e.root != root || !keys.contains(&e.key));
                    Ok(Flow::Close)
                }),
            });
            Ok(true)
        })
    }

    fn read(&self) -> Result<Flow, String> {
        let entry = self.entries.get(self.list.index).ok_or("No session")?;
        let text = screen(&entry.key)
            .ok_or("No screen was saved. Settings can turn on Keep last screens")?;
        let (name, root) = (entry.name.clone(), self.root.clone());
        let entries = self.entries.clone();
        Ok(Flow::then(move |app| {
            app.overlay.open(Screen {
                name,
                lines: text.lines().map(str::to_owned).collect(),
                up: 0,
                most: Cell::new(0),
                back: Some((root, entries)),
            });
            Ok(true)
        }))
    }

    fn act(&mut self, action: BeforeAction) -> Result<Flow, String> {
        match action {
            BeforeAction::Dismiss => Ok(self.dismiss()),
            BeforeAction::Screen => self.read(),
            BeforeAction::Show => Ok(Flow::Stay),
        }
    }
}

pub fn count(n: usize) -> String {
    format!("{n} session{}", if n == 1 { "" } else { "s" })
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let p = theme::get();
        layout.targets.clear();
        let r = frame(f);
        let keys = app.show_keys() && r.width >= 66;
        let head = Line::from(vec![
            "Sessions from before".bold().fg(p.mint),
            "   /   ".fg(p.rule),
            fit(&label(&self.root), r.width.saturating_sub(27)).fg(p.text),
        ]);
        row(f, r, 0, head);
        let detail = if r.height >= 14 { 2 } else { 1 };
        let list = Rect {
            y: r.y + 1,
            height: r.height - detail - 3,
            ..r
        };
        layout.picker_list = list;
        let room = usize::from(list.height);
        let first = self.list.first(self.entries.len(), room);
        for (n, i) in (first..self.entries.len()).take(room).enumerate() {
            let entry = &self.entries[i];
            let line = strip(list, n as u16);
            let marked = i == self.list.index;
            if marked {
                paint(f, line, p.selected);
            }
            let (text, ink) = match &self.plans[i] {
                None => ("…".to_owned(), p.muted),
                Some(Ok(note)) if note.starts_with(NEVER) => (note.clone(), p.red),
                Some(Ok(note)) => (note.clone(), p.muted),
                Some(Err(why)) => (why.clone(), p.gold),
            };
            let mark = match (&self.plans[i], self.chosen[i]) {
                (Some(Err(_)), _) => " -  ",
                (_, true) => "[x] ",
                (_, false) => "[ ] ",
            };
            let name = fit(&clean(&entry.name), line.width / 3);
            let used = 4 + name.width() as u16 + 2;
            row(
                f,
                line,
                0,
                Line::from(vec![
                    mark.fg(if self.chosen[i] { p.mint } else { p.muted }),
                    name.fg(p.text),
                    "  ".into(),
                    fit(&clean(&text), line.width.saturating_sub(used)).fg(ink),
                ]),
            );
            layout.add(line, Action::Choice(i));
        }
        if let Some(entry) = self.entries.get(self.list.index) {
            let folder = clean(&entry.folder().to_string_lossy());
            let seen = format!("Last seen {}", ago(entry.seen));
            let below = strip(r, r.height - 2 - detail);
            if detail == 1 {
                row(
                    f,
                    below,
                    0,
                    fit(&format!("{seen} · {folder}"), r.width).fg(p.muted),
                );
            } else {
                row(f, below, 0, fit(&folder, r.width).fg(p.muted));
                row(f, strip(below, 1), 0, seen.fg(p.muted));
            }
        }
        if let Some(error) = &app.error {
            row(
                f,
                strip(r, r.height - 2),
                0,
                fit(&clean(error), r.width).fg(p.red),
            );
        } else {
            row(
                f,
                strip(r, r.height - 2),
                0,
                "Nothing starts until you open it.".fg(p.muted),
            );
        }
        let bar = strip(r, r.height - 1);
        let mut x = 0;
        for (key, title, action) in [
            ("Esc".into(), "Close", Action::Cancel),
            (
                before::FORGET.key(),
                "Forget",
                Action::Before(BeforeAction::Dismiss),
            ),
            (
                before::SCREEN.key(),
                "Screen",
                Action::Before(BeforeAction::Screen),
            ),
        ] {
            let key = if keys { key.as_str() } else { "" };
            let extra = if key.is_empty() { 2 } else { key.width() + 5 };
            let width = (title.width() + extra) as u16;
            layout.shortcut(f, cut(bar, x, width), key, title, false, action);
            x += width + 1;
        }
        let title = format!("Open {}", self.keys().len());
        let width = (title.width() + if keys { 10 } else { 2 }) as u16;
        let button = cut(bar, bar.width.saturating_sub(width), width);
        let key = if keys { "Enter" } else { "" };
        layout.shortcut(f, button, key, &title, true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        match event {
            Event::Key(k) => {
                let page = usize::from(app.layout.picker_list.height);
                if self.list.key(&k, self.entries.len(), page) {
                    return Ok(Flow::Stay);
                }
                match k.code {
                    KeyPress::Esc => Ok(Flow::Close),
                    KeyPress::Char('c') if k.modifiers.contains(Mod::CONTROL) => Ok(Flow::Close),
                    _ if before::CHOOSE.pressed(&k) => {
                        self.toggle(self.list.index);
                        Ok(Flow::Stay)
                    }
                    KeyPress::Enter => self.submit(),
                    _ if before::FORGET.pressed(&k) => self.act(BeforeAction::Dismiss),
                    _ if before::SCREEN.pressed(&k) => self.act(BeforeAction::Screen),
                    _ => Ok(Flow::Stay),
                }
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => {
                    self.list.scroll(-1);
                    Ok(Flow::Stay)
                }
                MouseEventKind::ScrollDown => {
                    self.list.scroll(1);
                    Ok(Flow::Stay)
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Choice(i)) => {
                            self.list.select(i);
                            self.toggle(i);
                            Ok(Flow::Stay)
                        }
                        Some(Action::Submit) => self.submit(),
                        Some(Action::Cancel) => Ok(Flow::Close),
                        Some(Action::Before(action)) => self.act(action),
                        _ => Ok(Flow::Stay),
                    }
                }
                _ => Ok(Flow::Stay),
            },
            _ => Ok(Flow::Stay),
        }
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self.look.as_ref()?.try_recv() {
            Ok(plans) => {
                self.look = None;
                self.planned(plans);
            }
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => self.look = None,
        }
        Some(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

/// The saved end of an old session.
struct Screen {
    name: String,
    lines: Vec<String>,
    /// Rows above the end.
    up: usize,
    most: Cell<usize>,
    back: Option<(PathBuf, Vec<Entry>)>,
}

impl Screen {
    fn scroll(&mut self, up: isize) {
        self.up = self.up.saturating_add_signed(up).min(self.most.get());
    }

    fn close(&mut self) -> Flow {
        let Some((root, entries)) = self.back.take() else {
            return Flow::Close;
        };
        Flow::then(move |app| {
            app.overlay
                .open(Dialog::open(root, entries, app.reports.clone()));
            Ok(true)
        })
    }
}

impl Overlay for Screen {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        layout.targets.clear();
        let r = frame(f);
        let title = format!("Last screen of {}", clean(&self.name));
        row(f, r, 0, fit(&title, r.width).bold().fg(p.mint));
        let body = Rect {
            y: r.y + 1,
            height: r.height - 2,
            ..r
        };
        let room = usize::from(body.height);
        self.most.set(self.lines.len().saturating_sub(room));
        let first = self.most.get().saturating_sub(self.up);
        for (n, line) in self.lines.iter().skip(first).take(room).enumerate() {
            row(f, body, n as u16, fit(line, body.width).fg(p.text));
        }
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 11), "Esc", "Back", false, Action::Cancel);
        if self.most.get() > 0 {
            let note = "↑ ↓ scroll";
            let at = bar.width.saturating_sub(note.width() as u16);
            row(f, cut(bar, at, bar.width - at), 0, note.fg(p.muted));
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let page = usize::from(app.layout.screen.height / 2) as isize;
        match event {
            Event::Key(k) => match k.code {
                KeyPress::Esc | KeyPress::Enter => return Ok(self.close()),
                KeyPress::Up => self.scroll(1),
                KeyPress::Down => self.scroll(-1),
                KeyPress::PageUp => self.scroll(page),
                KeyPress::PageDown => self.scroll(-page),
                _ => {}
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.scroll(3),
                MouseEventKind::ScrollDown => self.scroll(-3),
                MouseEventKind::Down(MouseButton::Left)
                    if app.layout.hit((m.column, m.row).into()) == Some(Action::Cancel) =>
                {
                    return Ok(self.close());
                }
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
