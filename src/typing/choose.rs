//! The part of a dialog that sends text: the sessions to choose from, the
//! exact text and the answer of the one it went to.
use super::{To, candidates, deliver};
use crate::{
    Action, App, Page,
    diff::plain,
    sessions::{Session, clean},
    theme,
    ui::{Layout, cut, label, row, strip},
    widgets::List,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Paragraph, Wrap},
};
use std::{
    cell::Cell,
    sync::mpsc::{self, Receiver},
    thread,
};

pub struct Choose {
    pub text: String,
    pub sessions: Vec<Session>,
    /// The worktree of each session that is in another one.
    places: Vec<String>,
    pub list: List,
    offset: u16,
    last: Cell<u16>,
    result: Option<Receiver<Result<String, String>>>,
}

impl Choose {
    /// The sessions of the current worktree. `last` got the text before.
    pub fn new(app: &App, text: String, last: Option<&str>) -> Self {
        let w = app.current();
        // The tab in front first, then the others.
        let mut tabs: Vec<_> = (0..w.tabs.len()).collect();
        tabs.sort_by_key(|&i| Some(i) != w.active);
        let shown = tabs.into_iter().filter_map(|i| match w.tabs[i].page {
            Page::Terminal(id) => Some(id),
            _ => None,
        });
        let shown: Vec<_> = shown.collect();
        let sessions = if app.offline { &[][..] } else { &w.sessions };
        let sessions = candidates(sessions, &shown, last);
        Self {
            text,
            places: vec![String::new(); sessions.len()],
            sessions,
            list: List::default(),
            offset: 0,
            last: Cell::new(0),
            result: None,
        }
    }

    /// Offer the sessions of the other worktrees after them.
    pub fn everywhere(mut self, app: &App) -> Self {
        for (i, w) in app.trees.iter().enumerate() {
            if i == app.selected || app.offline {
                continue;
            }
            let project = label(&w.tree.project);
            let place = match w.tree.git {
                true => format!("{project} · {}", clean(&w.tree.branch)),
                false => project,
            };
            let more = candidates(&w.sessions, &[], None);
            self.places.extend(more.iter().map(|_| place.clone()));
            self.sessions.extend(more);
        }
        self
    }

    /// Whether the chosen session is in another worktree.
    pub fn elsewhere(&self) -> bool {
        let place = self.places.get(self.list.index);
        place.is_some_and(|p| !p.is_empty())
    }

    pub fn busy(&self) -> bool {
        self.result.is_some()
    }

    pub fn scroll(&mut self, delta: i16) {
        self.offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.last.get());
    }

    /// The text does not change any more once it is on its way.
    pub fn send(&mut self, enter: bool) -> Result<(), String> {
        if self.busy() {
            return Ok(());
        }
        let session = self.sessions.get(self.list.index);
        let to = session
            .map(To::from)
            .ok_or("No live session in this worktree. Copy the text instead.")?;
        let text = self.text.clone();
        let (send, result) = mpsc::channel();
        thread::spawn(move || send.send(deliver(&to, &text, enter)));
        self.result = Some(result);
        Ok(())
    }

    /// The name of the session once it has the text, or why it has not.
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = match self.result.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Sending stopped".into()),
        };
        self.result = None;
        Some(result)
    }

    /// Everything between the title and the buttons. `enter` is whether Enter
    /// follows, with the action that changes it.
    pub fn draw(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        area: Rect,
        pick: impl Fn(usize) -> Action,
        enter: Option<(bool, Action)>,
    ) {
        let p = theme::get();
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
            if !self.places[n].is_empty() {
                detail.push_str(&format!(" · in {}", self.places[n]));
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
            layout.add(r, pick(n));
        }
        let mut y = 1 + shown as u16;
        if let Some((on, action)) = enter {
            let mark = if on { "☑" } else { "☐" };
            let toggle = strip(area, y);
            let text = format!("{mark} Press Enter after the text");
            row(f, toggle, 0, text.fg(p.text));
            layout.add(cut(toggle, 0, 30), action);
            y += 1;
        }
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
