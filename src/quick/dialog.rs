//! The list of quick commands, and the question before a repository's one
//! runs for the first time.
use super::{Entry, Listing, Quick, Run, Source, Values, change, expand, find, form::Form};
use crate::keys::quick as keys;
use crate::{
    Action, App,
    app::QuickAction,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme,
    tree::fit,
    typing::To,
    ui::{ClearOverlay, Layout, cut, inset, label, row, strip},
    widgets::{Confirm, Finder, Reply},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, BorderType},
};
use std::{path::PathBuf, sync::mpsc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Where a command chosen here goes.
#[derive(Clone)]
pub struct Place {
    pub root: PathBuf,
    pub project: PathBuf,
    pub values: Values,
    /// The open session with what is in front there.
    pub session: Option<To>,
}

pub struct Dialog {
    place: Place,
    load: Option<mpsc::Receiver<Listing>>,
    entries: Vec<Entry>,
    finder: Finder,
    /// Selected once the list is there.
    wanted: Option<Quick>,
    message: Option<String>,
}

pub(super) fn frame(f: &mut Frame, width: u16, height: u16) -> Rect {
    let p = theme::get();
    let a = f.area();
    let (w, h) = (a.width.min(width), a.height.min(height));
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

/// What a row says. The text is searchable too.
fn line(entry: &Entry) -> String {
    let text = entry.quick.text.split_whitespace();
    let text: Vec<_> = text.take(40).collect();
    let from = match entry.source {
        Source::User => "",
        Source::Repository { .. } => "  ·  repository",
    };
    clean(&format!(
        "{}  ·  {}{from}",
        entry.quick.name,
        text.join(" ")
    ))
}

impl Dialog {
    pub fn open(place: Place, wanted: Option<Quick>) -> Self {
        let (tx, rx) = mpsc::channel();
        let project = place.project.clone();
        std::thread::spawn(move || {
            let _ = tx.send(super::load(&project));
        });
        Self {
            load: Some(rx),
            wanted,
            ..Self::with(place, Listing::default())
        }
    }

    pub(super) fn with(place: Place, listing: Listing) -> Self {
        let mut dialog = Self {
            place,
            load: None,
            entries: vec![],
            finder: Finder::new(vec![]),
            wanted: None,
            message: None,
        };
        dialog.fill(listing);
        dialog
    }

    fn fill(&mut self, listing: Listing) {
        self.entries = listing.entries;
        self.finder.replace(self.entries.iter().map(line).collect());
        if let Some(wanted) = self.wanted.take()
            && let Some(i) = self.entries.iter().position(|e| e.quick == wanted)
        {
            self.finder.select(i);
        }
        self.message = listing.problem;
    }

    fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.finder.selected()?)
    }

    /// The selected entry when it is the user's own to change.
    fn own(&self) -> Result<&Quick, String> {
        match self.selected() {
            None => Err("Select a command first".into()),
            Some(entry) if entry.source == Source::User => Ok(&entry.quick),
            Some(_) => Err("It comes from the repository. Edit .slc.toml there".into()),
        }
    }

    fn text(&self, quick: &Quick) -> Result<String, String> {
        // An agent reads text, a shell reads words.
        let agent = self.place.session.as_ref().is_some_and(To::agent);
        expand(
            &quick.text,
            &self.place.values,
            quick.run == Run::Tab || !agent,
        )
    }

    fn run(&self) -> Result<Flow, String> {
        let Some(entry) = self.selected().cloned() else {
            return Ok(Flow::Stay);
        };
        let text = self.text(&entry.quick)?;
        if entry.quick.run != Run::Tab && self.place.session.is_none() {
            return Err("Open a session's tab first. This goes into the open one".into());
        }
        let place = self.place.clone();
        if entry.source == (Source::Repository { approved: false }) {
            return Ok(Flow::then(move |app| {
                app.overlay.open(Approval {
                    place,
                    quick: entry.quick,
                    text,
                    top: 0,
                    most: Default::default(),
                });
                Ok(true)
            }));
        }
        Ok(Flow::then(move |app| {
            app.run_quick(&place, &entry.quick, text);
            Ok(true)
        }))
    }

    fn edit(&self, quick: Option<Quick>) -> Flow {
        let place = self.place.clone();
        Flow::then(move |app| {
            app.overlay.open(Form::new(place, quick));
            Ok(true)
        })
    }

    fn delete(&self) -> Result<Flow, String> {
        let quick = self.own()?.clone();
        let place = self.place.clone();
        Ok(Flow::then(move |app| {
            app.overlay.open(Confirm {
                title: "Delete quick command?".into(),
                note: "Its text is not kept anywhere else.".into(),
                items: vec![quick.name.clone(), quick.text.replace('\n', " ")],
                button: "Delete",
                run: Box::new(move |_| {
                    change(|all| {
                        let i = find(all, &quick)?;
                        all.remove(i);
                        Ok(())
                    })?;
                    let place = place.clone();
                    Ok(Flow::then(move |app| {
                        app.overlay.open(Dialog::open(place, None));
                        Ok(true)
                    }))
                }),
            });
            Ok(true)
        }))
    }

    /// Swap with the neighbour in this list. Commands of other projects that
    /// lie between them in the file keep their places.
    fn shift(&mut self, up: bool) -> Result<Flow, String> {
        if !self.finder.query().is_empty() {
            return Err("Clear the search to change the order".into());
        }
        let quick = self.own()?.clone();
        let i = self.finder.selected().unwrap_or(0);
        let other = if up { i.checked_sub(1) } else { Some(i + 1) };
        let Some(other) = other.and_then(|i| self.entries.get(i)) else {
            return Ok(Flow::Stay);
        };
        if other.source != Source::User {
            return Ok(Flow::Stay);
        }
        let other = other.quick.clone();
        change(|all| {
            let (a, b) = (find(all, &quick)?, find(all, &other)?);
            all.swap(a, b);
            Ok(())
        })?;
        let place = self.place.clone();
        *self = Self::open(place, Some(quick));
        Ok(Flow::Stay)
    }

    fn act(&mut self, action: QuickAction) -> Result<Flow, String> {
        match action {
            QuickAction::New => Ok(self.edit(None)),
            QuickAction::Edit => self.own().cloned().map(|q| self.edit(Some(q))),
            QuickAction::Delete => self.delete(),
            QuickAction::Up => self.shift(true),
            QuickAction::Down => self.shift(false),
            _ => Ok(Flow::Stay),
        }
    }

    fn handle(&mut self, app: &App, event: Event) -> Result<Flow, String> {
        if let Event::Key(k) = &event {
            let actions = [
                (keys::NEW, QuickAction::New),
                (keys::EDIT, QuickAction::Edit),
                (keys::DELETE, QuickAction::Delete),
                (keys::UP, QuickAction::Up),
                (keys::DOWN, QuickAction::Down),
            ];
            if let Some((_, action)) = actions.into_iter().find(|(s, _)| s.pressed(k)) {
                return self.act(action);
            }
        }
        if self.finder.event(&event) == Reply::Handled {
            return Ok(Flow::Stay);
        }
        match event {
            Event::Key(k) => {
                let ctrl = k.modifiers.contains(Mod::CONTROL);
                match k.code {
                    Key::Esc => Ok(Flow::Close),
                    Key::Char('c') if ctrl => Ok(Flow::Close),
                    Key::Enter => self.run(),
                    _ => Ok(Flow::Stay),
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    // The first click selects, so that the text can be read.
                    Some(Action::Choice(i)) if self.finder.selected() == Some(i) => self.run(),
                    Some(Action::Choice(i)) => {
                        self.finder.select(i);
                        Ok(Flow::Stay)
                    }
                    Some(Action::Submit) => self.run(),
                    Some(Action::Cancel) => Ok(Flow::Close),
                    Some(Action::Quick(action)) => self.act(action),
                    _ => Ok(Flow::Stay),
                }
            }
            _ => Ok(Flow::Stay),
        }
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let p = theme::get();
        layout.targets.clear();
        let r = frame(f, 78, 22);
        let shown = app.show_keys() && r.width >= 66;
        row(
            f,
            r,
            0,
            Line::from(vec![
                "Quick commands".bold().fg(p.mint),
                "   /   ".fg(p.rule),
                fit(&label(&self.place.project), r.width.saturating_sub(21)).fg(p.text),
            ]),
        );
        let detail = if r.height >= 14 { 3 } else { 1 };
        let list = Rect {
            y: r.y + 1,
            height: r.height - detail - 4,
            ..r
        };
        layout.picker_list = list;
        if self.entries.is_empty() {
            let note = if self.load.is_some() {
                "Loading…"
            } else {
                "None yet. Click New to save a build, a test or a prompt."
            };
            row(f, list, 0, fit(note, list.width).fg(p.muted));
        } else {
            self.finder.draw(f, layout, list, Action::Choice);
        }
        let below = Rect {
            y: list.bottom(),
            height: detail,
            ..r
        };
        if let Some(entry) = self.selected() {
            let mut head = entry.quick.run.name().to_owned();
            if entry.source == (Source::Repository { approved: false }) {
                head += " · asks before the first run";
            }
            let (text, ink) = match self.text(&entry.quick) {
                Ok(text) => (text, p.text),
                Err(e) => (e, p.gold),
            };
            if detail == 1 {
                let text = format!("{head} · {}", clean(&text.replace('\n', " ⏎ ")));
                row(f, below, 0, fit(&text, below.width).fg(ink));
            } else {
                row(f, below, 0, head.fg(p.muted));
                for (i, line) in wrap(&text, below.width).into_iter().take(2).enumerate() {
                    row(f, below, 1 + i as u16, line.fg(ink));
                }
            }
        }
        if let Some(message) = &self.message {
            row(
                f,
                strip(r, r.height - 3),
                0,
                fit(&clean(message), r.width).fg(p.red),
            );
        }
        let tools = strip(r, r.height - 2);
        let mut x = 0;
        for (key, title, action) in [
            (keys::NEW.key(), "New", QuickAction::New),
            (keys::EDIT.key(), "Edit", QuickAction::Edit),
            (keys::DELETE.key(), "Delete", QuickAction::Delete),
            (keys::UP.key(), "↑", QuickAction::Up),
            (keys::DOWN.key(), "↓", QuickAction::Down),
        ] {
            let key = if shown { key.as_str() } else { "" };
            let extra = if key.is_empty() { 2 } else { key.width() + 5 };
            let width = (title.width() + extra) as u16;
            layout.shortcut(
                f,
                cut(tools, x, width),
                key,
                title,
                false,
                Action::Quick(action),
            );
            x += width + 1;
        }
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Close", false, Action::Cancel);
        let run = cut(bar, bar.width.saturating_sub(13), 13);
        layout.shortcut(f, run, "Enter", "Run", true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        if matches!(event, Event::Key(_) | Event::Paste(_))
            || matches!(event, Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left))
        {
            self.message = None;
        }
        Ok(self.handle(app, event).unwrap_or_else(|e| {
            self.message = Some(e);
            Flow::Stay
        }))
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self.load.as_ref()?.try_recv() {
            Ok(listing) => {
                self.load = None;
                self.fill(listing);
            }
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => self.load = None,
        }
        Some(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

/// Every character of the text, broken at the width and at its line ends.
pub(super) fn wrap(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(2));
    let mut lines = vec![];
    for source in text.lines() {
        let mut line = String::new();
        let mut used = 0;
        for g in source.graphemes(true) {
            let g = if g == "\t" { "    " } else { g };
            if used + g.width() > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            used += g.width();
            line.push_str(g);
        }
        lines.push(line);
    }
    lines
}

/// Shows the whole text of a repository's command. It runs only from here
/// until the user has agreed to exactly this text.
pub struct Approval {
    place: Place,
    quick: Quick,
    text: String,
    top: usize,
    most: std::cell::Cell<usize>,
}

impl Approval {
    fn scroll(&mut self, delta: isize) {
        self.top = self.top.saturating_add_signed(delta).min(self.most.get());
    }

    fn agree(&self) -> Result<Flow, String> {
        super::approve(&self.place.project, &self.quick)?;
        let (place, quick, text) = (self.place.clone(), self.quick.clone(), self.text.clone());
        Ok(Flow::then(move |app| {
            app.run_quick(&place, &quick, text);
            Ok(true)
        }))
    }
}

impl Overlay for Approval {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let p = theme::get();
        layout.targets.clear();
        let r = frame(f, 78, 22);
        row(f, r, 0, "Run this from the repository?".bold().fg(p.mint));
        let what = format!("{} · {}", self.quick.run.name(), clean(&self.quick.name));
        row(f, r, 1, fit(&what, r.width).fg(p.muted));
        let body = Rect {
            y: r.y + 2,
            height: r.height - 4,
            ..r
        };
        let lines = wrap(&self.quick.text, body.width);
        let room = usize::from(body.height);
        self.most.set(lines.len().saturating_sub(room));
        let top = self.top.min(self.most.get());
        for (i, line) in lines.iter().skip(top).take(room).enumerate() {
            row(f, body, i as u16, line.clone().fg(p.text));
        }
        let rest = lines.len() - (top + room).min(lines.len());
        let note = if let Some(error) = &app.error {
            clean(error).fg(p.red)
        } else if rest > 0 {
            format!("↓ {rest} more lines").fg(p.gold)
        } else {
            "Asked again when the text changes.".fg(p.muted)
        };
        row(f, strip(r, r.height - 2), 0, note);
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let run = cut(bar, bar.width.saturating_sub(23), 23);
        layout.shortcut(f, run, "Enter", "Approve & run", true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let action = match event {
            Event::Key(k) => match k.code {
                Key::Esc => Some(Action::Cancel),
                Key::Enter => Some(Action::Submit),
                Key::Up => return Ok(self.moved(-1)),
                Key::Down => return Ok(self.moved(1)),
                Key::PageUp => return Ok(self.moved(-8)),
                Key::PageDown => return Ok(self.moved(8)),
                _ => None,
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => return Ok(self.moved(-3)),
                MouseEventKind::ScrollDown => return Ok(self.moved(3)),
                MouseEventKind::Down(MouseButton::Left) => app.layout.hit((m.column, m.row).into()),
                _ => None,
            },
            _ => None,
        };
        match action {
            Some(Action::Cancel) => {
                let place = self.place.clone();
                let quick = self.quick.clone();
                Ok(Flow::then(move |app| {
                    app.overlay.open(Dialog::open(place, Some(quick)));
                    Ok(true)
                }))
            }
            Some(Action::Submit) => self.agree(),
            _ => Ok(Flow::Stay),
        }
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

impl Approval {
    fn moved(&mut self, delta: isize) -> Flow {
        self.scroll(delta);
        Flow::Stay
    }
}
