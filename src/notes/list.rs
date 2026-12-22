//! All notes of the worktree: choose some, then send, copy, resolve or
//! delete them. Before sending, the exact text and its destination show.
use super::{
    Note,
    form::{Form, compose},
    send::{self, candidates},
    store::Op,
};
use crate::{
    Action, App, Page,
    app::ReviewAction,
    context_menu,
    diff::plain,
    overlay::{Flow, Overlay},
    sessions::{Session, clean},
    theme, tree,
    ui::{ClearOverlay, Layout, cut, inset, row, strip},
    widgets::{Confirm, List},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, Paragraph, Wrap},
};
use std::{
    cell::Cell,
    collections::HashSet,
    sync::mpsc::{self, Receiver},
    thread,
};

/// The buttons of the dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Row(usize),
    Check(usize),
    All,
    Show,
    Edit,
    Send,
    Copy,
    Resolve,
    Delete,
    /// Delete the sent and the resolved notes.
    Clear,
    Close,
    // While sending.
    Session(usize),
    Enter,
    Back,
}

struct Sending {
    /// The notes as they are in the text.
    notes: Vec<(u64, String)>,
    text: String,
    sessions: Vec<Session>,
    list: List,
    offset: u16,
    last: Cell<u16>,
    result: Option<Receiver<Result<String, String>>>,
}

pub struct Dialog {
    chosen: HashSet<u64>,
    list: List,
    sending: Option<Sending>,
    message: Result<String, String>,
}

/// What still asks for work, in the order of the files.
fn ordered(app: &App) -> Vec<&Note> {
    let mut notes: Vec<_> = app.book().notes.iter().collect();
    notes.sort_by(|a, b| {
        (a.resolved, &a.path, a.line, a.id).cmp(&(b.resolved, &b.path, b.line, b.id))
    });
    notes
}

impl Dialog {
    /// All unsent notes are chosen, or all open ones when each was sent.
    pub fn new(app: &App) -> Self {
        let open = || app.book().open();
        let unsent: HashSet<_> = open().filter(|n| n.sent.is_none()).map(|n| n.id).collect();
        Self {
            chosen: if unsent.is_empty() {
                open().map(|n| n.id).collect()
            } else {
                unsent
            },
            list: List::default(),
            sending: None,
            message: Ok(String::new()),
        }
    }

    /// The chosen notes that still exist, in the order of the list.
    fn chosen(&self, app: &App) -> Vec<u64> {
        let notes = ordered(app).into_iter().map(|n| n.id);
        notes.filter(|id| self.chosen.contains(id)).collect()
    }

    fn at(&self, app: &App) -> Option<Note> {
        ordered(app).get(self.list.index).map(|n| (*n).clone())
    }

    fn check(&mut self, id: u64) {
        if !self.chosen.remove(&id) {
            self.chosen.insert(id);
        }
    }

    fn choose(&mut self, app: &mut App, choice: Choice) -> Result<Flow, String> {
        self.message = Ok(String::new());
        let ids = self.chosen(app);
        let need = |ids: &[u64]| {
            (!ids.is_empty())
                .then_some(())
                .ok_or_else(|| "Choose a note first".to_owned())
        };
        match choice {
            Choice::Close => return Ok(Flow::Close),
            Choice::Row(i) => self.list.index = i,
            Choice::Check(i) => {
                self.list.index = i;
                if let Some(note) = self.at(app) {
                    self.check(note.id);
                }
            }
            Choice::All => {
                let all = app.book().notes.iter().map(|n| n.id);
                self.chosen = if ids.len() == app.book().notes.len() {
                    HashSet::new()
                } else {
                    all.collect()
                };
            }
            Choice::Show => {
                if let Some(note) = self.at(app) {
                    return Ok(Flow::then(move |app| app.show_note(&note).map(|()| true)));
                }
            }
            Choice::Edit => {
                if let Some(note) = self.at(app) {
                    let form = Form::edit(app.current().tree.root.clone(), &note);
                    return Ok(Flow::then(move |app| {
                        app.overlay.open(form);
                        Ok(true)
                    }));
                }
            }
            Choice::Copy => {
                need(&ids)?;
                let text = match &self.sending {
                    Some(sending) => sending.text.clone(),
                    None => compose(app, &ids),
                };
                context_menu::copy_bytes(text.as_bytes())?;
                self.message = Ok("Copied".into());
            }
            Choice::Resolve => {
                need(&ids)?;
                let open = app.book().open().any(|n| ids.contains(&n.id));
                app.save_note(Op::Resolve(ids, open));
            }
            Choice::Delete => {
                need(&ids)?;
                return Ok(Flow::then(move |app| {
                    app.overlay.open(ask_to_delete(app, ids, true));
                    Ok(true)
                }));
            }
            Choice::Clear => {
                let done = |n: &&Note| n.resolved || n.sent.is_some();
                let ids: Vec<_> = app.book().notes.iter().filter(done).map(|n| n.id).collect();
                if ids.is_empty() {
                    return Err("No note is sent or resolved".into());
                }
                return Ok(Flow::then(move |app| {
                    app.overlay.open(ask_to_delete(app, ids, true));
                    Ok(true)
                }));
            }
            Choice::Send => match &mut self.sending {
                None => {
                    need(&ids)?;
                    self.sending = Some(Sending::new(app, ids));
                }
                Some(sending) if sending.result.is_none() => {
                    let session = sending.sessions.get(sending.list.index);
                    let to = session
                        .map(send::To::from)
                        .ok_or("No live session in this worktree. Copy the text instead.")?;
                    let (text, enter) = (sending.text.clone(), app.notes.enter);
                    let (send, result) = mpsc::channel();
                    thread::spawn(move || send.send(send::deliver(&to, &text, enter)));
                    sending.result = Some(result);
                }
                Some(_) => {}
            },
            Choice::Session(i) => {
                if let Some(sending) = &mut self.sending {
                    sending.list.index = i;
                }
            }
            Choice::Enter => app.notes.enter = !app.notes.enter,
            // What is on its way cannot be taken back.
            Choice::Back if self.busy() => {}
            Choice::Back => self.sending = None,
        }
        Ok(Flow::Stay)
    }

    fn busy(&self) -> bool {
        self.sending.as_ref().is_some_and(|s| s.result.is_some())
    }

    fn key(&mut self, app: &App, key: &crossterm::event::KeyEvent) -> Option<Choice> {
        let control = key.modifiers.intersects(Mod::CONTROL | Mod::ALT);
        if let Some(sending) = &mut self.sending {
            if sending.result.is_some() {
                return None;
            }
            match key.code {
                Key::Up | Key::Down => {
                    sending.list.key(key, sending.sessions.len(), 1);
                }
                Key::PageUp => sending.scroll(-5),
                Key::PageDown => sending.scroll(5),
                Key::Enter => return Some(Choice::Send),
                Key::Esc | Key::Backspace => return Some(Choice::Back),
                Key::Tab | Key::Char(' ') => return Some(Choice::Enter),
                Key::Char('c') if !control => return Some(Choice::Copy),
                _ => {}
            }
            return None;
        }
        if self.list.key(key, app.book().notes.len(), 5) || control {
            return None;
        }
        Some(match key.code {
            Key::Esc | Key::Char('q') => Choice::Close,
            Key::Char(' ') => Choice::Check(self.list.index),
            Key::Enter => Choice::Show,
            Key::Char('a') => Choice::All,
            Key::Char('s') => Choice::Send,
            Key::Char('c') => Choice::Copy,
            Key::Char('r') => Choice::Resolve,
            Key::Char('d') | Key::Delete => Choice::Delete,
            Key::Char('e') => Choice::Edit,
            _ => return None,
        })
    }
}

impl Sending {
    fn new(app: &App, ids: Vec<u64>) -> Self {
        let w = app.current();
        // The tab in front first, then the others.
        let mut tabs: Vec<_> = (0..w.tabs.len()).collect();
        tabs.sort_by_key(|&i| Some(i) != w.active);
        let shown = tabs.into_iter().filter_map(|i| match w.tabs[i].page {
            Page::Terminal(id) => Some(id),
            _ => None,
        });
        let sent = app.book().notes.iter().filter_map(|n| n.sent.as_ref());
        let last = sent.max_by_key(|s| s.at).map(|s| s.session.clone());
        let shown: Vec<_> = shown.collect();
        let sessions = if app.offline { &[][..] } else { &w.sessions };
        let notes = app.book().notes.iter().filter(|n| ids.contains(&n.id));
        Self {
            text: compose(app, &ids),
            sessions: candidates(sessions, &shown, last.as_deref()),
            notes: notes.map(|n| (n.id, n.text.clone())).collect(),
            list: List::default(),
            offset: 0,
            last: Cell::new(0),
            result: None,
        }
    }

    fn scroll(&mut self, delta: i16) {
        self.offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.last.get());
    }

    fn draw(&self, f: &mut Frame, layout: &mut Layout, area: Rect, app: &App) {
        let p = theme::get();
        let button = |choice| Action::Review(ReviewAction::Notes(choice));
        let count = self.sessions.len().max(1);
        // The text to send keeps most of the room.
        let shown = count.min(usize::from(area.height.saturating_sub(5) / 3).max(1));
        let first = self.list.first(self.sessions.len(), shown);
        if self.sessions.is_empty() {
            row(f, area, 1, "No live session in this worktree".fg(p.gold));
        }
        for (n, session) in self.sessions.iter().enumerate().skip(first).take(shown) {
            let r = strip(area, 1 + (n - first) as u16);
            let here = n == self.list.index;
            if here {
                f.buffer_mut().set_style(r, Style::new().bg(p.selected));
            }
            let kind = session.agent_program.as_deref().unwrap_or("shell");
            let mut detail = format!("  {}", clean(kind));
            if let Some(state) = session.activity.state {
                detail.push_str(&format!(" · {}", state.word()));
            }
            if !session.title.is_empty() {
                detail.push_str(&format!(" · {}", session.title));
            }
            let mark = if here { "◉ " } else { "○ " };
            let line = vec![
                mark.fg(if here { p.mint } else { p.muted }),
                session.name.clone().fg(p.text).bold(),
                detail.fg(p.muted),
            ];
            row(f, r, 0, Line::from(line));
            layout.add(r, button(Choice::Session(n)));
        }
        let mut y = 1 + shown as u16;
        let mark = if app.notes.enter { "☑" } else { "☐" };
        let toggle = strip(area, y);
        row(
            f,
            toggle,
            0,
            format!("{mark} Press Enter after the text").fg(p.text),
        );
        layout.add(cut(toggle, 0, 30), button(Choice::Enter));
        y += 1;
        let body = Rect::new(
            area.x,
            area.y + y,
            area.width,
            area.height.saturating_sub(y + 1),
        );
        f.buffer_mut()
            .set_style(body, Style::new().bg(p.base).fg(p.text));
        let text = self
            .text
            .lines()
            .map(|l| Line::from(plain(l)))
            .collect::<Vec<_>>();
        let text = Paragraph::new(text).wrap(Wrap { trim: false });
        let lines = text.line_count(body.width);
        let last = lines
            .saturating_sub(body.height.into())
            .min(u16::MAX.into()) as u16;
        self.last.set(last);
        f.render_widget(text.scroll((self.offset.min(last), 0)), body);
        if last > 0 {
            let more = format!(" {}/{} ", self.offset.min(last) + body.height, lines);
            let width = more.len() as u16;
            let at = Rect::new(
                body.right() - width.min(body.width),
                body.bottom() - 1,
                width.min(body.width),
                1,
            );
            row(f, at, 0, more.fg(p.muted).bg(p.side));
        }
    }
}

/// Ask before notes disappear. `list` returns to all notes afterwards.
pub fn ask_to_delete(app: &App, ids: Vec<u64>, list: bool) -> Confirm {
    let notes = app.book().notes.iter().filter(|n| ids.contains(&n.id));
    let items = notes
        .map(|n| {
            let text = n.text.lines().next().unwrap_or_default();
            format!("{}:{}  {text}", n.path.to_string_lossy(), n.lines())
        })
        .collect::<Vec<_>>();
    Confirm {
        title: match items.len() {
            1 => "Delete this note?".into(),
            n => format!("Delete {n} notes?"),
        },
        note: "What you wrote is lost. The code stays as it is.".into(),
        items,
        button: "Delete",
        run: Box::new(move |app| {
            app.save_note(Op::Remove(ids.clone()));
            Ok(if list {
                Flow::then(|app| {
                    app.overlay.open(Dialog::new(app));
                    Ok(true)
                })
            } else {
                Flow::Close
            })
        }),
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(96), a.height.min(32));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        f.render_widget(
            Block::bordered()
                .title(" Review notes ")
                .border_style(Style::new().fg(p.mint))
                .bg(p.side),
            outer,
        );
        let area = inset(outer, 2, 1);
        let head = strip(area, 0);
        let bar = strip(area, area.height - 1);
        let button = |choice| Action::Review(ReviewAction::Notes(choice));
        let (message, ink) = match &self.message {
            Ok(text) => (text, p.mint),
            Err(text) => (text, p.red),
        };
        let heading = |f: &mut Frame, text: String, room: u16| {
            // A result replaces the title until the next key.
            let line = if message.is_empty() {
                text.fg(p.mint).bold()
            } else {
                clean(message).fg(ink)
            };
            row(f, cut(head, 0, room), 0, line);
        };
        if let Some(sending) = &self.sending {
            let count = sending.notes.len();
            let title = match count {
                1 => "Send 1 note to".into(),
                n => format!("Send {n} notes to"),
            };
            sending.draw(f, layout, area, app);
            heading(f, title, head.width);
            layout.shortcut(
                f,
                cut(bar, 0, 10),
                "Esc",
                "Back",
                false,
                button(Choice::Back),
            );
            layout.shortcut(f, cut(bar, 11, 8), "c", "Copy", false, button(Choice::Copy));
            if !sending.sessions.is_empty() {
                let label = if self.busy() { "Sending…" } else { "Send" };
                let place = cut(bar, bar.width - 16, 16);
                layout.shortcut(f, place, "Enter", label, true, button(Choice::Send));
            }
            return;
        }
        let notes = ordered(app);
        let chosen = notes.iter().filter(|n| self.chosen.contains(&n.id)).count();
        let title = format!("{chosen} of {} chosen", notes.len());
        let buttons = [
            ("Close", Choice::Close),
            ("Clear done", Choice::Clear),
            ("All", Choice::All),
        ];
        let mut end = head.width;
        for (label, choice) in buttons {
            let width = label.len() as u16 + 2;
            if notes.is_empty() && choice != Choice::Close {
                continue;
            }
            end -= width;
            layout.button(f, cut(head, end, width), label, false, button(choice));
        }
        // An error needs the row more than the buttons do.
        heading(
            f,
            title,
            if self.message.is_err() {
                head.width
            } else {
                end
            },
        );
        if notes.is_empty() {
            row(f, area, 2, "No notes in this worktree".fg(p.text));
            row(
                f,
                area,
                3,
                "Select lines in a diff and press c.".fg(p.muted),
            );
            return;
        }
        let capacity = usize::from(area.height - 2) / 2;
        let first = self.list.first(notes.len(), capacity);
        for (n, note) in notes.iter().enumerate().skip(first).take(capacity) {
            let r = Rect::new(area.x, area.y + 1 + 2 * (n - first) as u16, area.width, 2);
            let here = n == self.list.index;
            if here {
                f.buffer_mut().set_style(r, Style::new().bg(p.selected));
            }
            let mark = if self.chosen.contains(&note.id) {
                "☑ "
            } else {
                "☐ "
            };
            let state = note.state();
            let room = r.width.saturating_sub(state.chars().count() as u16 + 3);
            let place = format!("{}:{}", clean(&note.path.to_string_lossy()), note.lines());
            let ink = if note.resolved { p.muted } else { p.text };
            let name = tree::fit(&place, room.max(12).saturating_sub(2));
            row(
                f,
                r,
                0,
                Line::from(vec![mark.fg(p.mint), name.fg(ink).bold()]),
            );
            let tone = if note.outdated { p.gold } else { p.muted };
            let used = room.max(12) + 1;
            row(
                f,
                cut(r, used, r.width),
                0,
                Line::from(state.fg(tone)).right_aligned(),
            );
            let text = note.text.lines().map(plain).collect::<Vec<_>>().join(" ");
            row(
                f,
                r,
                1,
                format!("  {text}").fg(if here { p.text } else { p.muted }),
            );
            layout.add(r, button(Choice::Row(n)));
            layout.add(cut(strip(r, 0), 0, 3), button(Choice::Check(n)));
        }
        let mut x = 0;
        for (key, label, choice) in [
            ("s", "Send…", Choice::Send),
            ("c", "Copy", Choice::Copy),
            ("r", "Resolve", Choice::Resolve),
            ("d", "Delete", Choice::Delete),
            ("Enter", "Show", Choice::Show),
            ("e", "Edit", Choice::Edit),
        ] {
            let wide = area.width >= 76;
            let extra = if wide { key.len() as u16 + 3 } else { 0 };
            let width = label.chars().count() as u16 + 2 + extra;
            let key = if wide { key } else { "" };
            // The line has room for all but Edit at the smallest size. Edit
            // is also a button of the note in the diff.
            if x + width <= bar.width {
                layout.shortcut(f, cut(bar, x, width), key, label, x == 0, button(choice));
                x += width;
            }
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let choice = match &event {
            Event::Key(key) => self.key(app, key),
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Review(ReviewAction::Notes(choice))) => Some(choice),
                        _ => None,
                    }
                }
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    let down = m.kind == MouseEventKind::ScrollDown;
                    match &mut self.sending {
                        Some(sending) => sending.scroll(if down { 3 } else { -3 }),
                        None => self.list.scroll(if down { 1 } else { -1 }),
                    }
                    None
                }
                _ => None,
            },
            _ => None,
        };
        let Some(choice) = choice else {
            if matches!(event, Event::Key(_)) && !self.busy() {
                self.message = Ok(String::new());
            }
            return Ok(Flow::Stay);
        };
        match self.choose(app, choice) {
            Ok(flow) => Ok(flow),
            Err(error) => {
                self.message = Err(error);
                Ok(Flow::Stay)
            }
        }
    }

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        let sending = self.sending.as_mut()?;
        let result = match sending.result.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Sending stopped".into()),
        };
        sending.result = None;
        match result {
            Ok(name) => {
                let notes = std::mem::take(&mut sending.notes);
                app.save_note(Op::Sent(notes, name.clone()));
                self.sending = None;
                self.chosen.clear();
                self.message = Ok(format!("Sent to {name}"));
            }
            Err(error) => self.message = Err(error),
        }
        Some(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
