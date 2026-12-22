//! Choose which open review comments an agent gets.
use crate::{
    Action, App,
    keys::hand_comments as keys,
    overlay::{Flow, Overlay},
    pages::request::context,
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, paint, row, strip},
    widgets::List,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use std::path::PathBuf;
use subline_forge::pull::Thread;
use unicode_width::UnicodeWidthStr;

/// All of them, among the positions of `Action::Choice`. The rows follow.
const ALL: usize = 0;

pub struct Pick {
    root: PathBuf,
    url: String,
    threads: Vec<(Thread, bool)>,
    list: List,
}

impl Pick {
    pub fn new(root: PathBuf, url: String, threads: Vec<Thread>) -> Self {
        Self {
            root,
            url,
            threads: threads.into_iter().map(|t| (t, true)).collect(),
            list: List::default(),
        }
    }

    fn count(&self) -> usize {
        self.threads.iter().filter(|(_, on)| *on).count()
    }

    fn turn(&mut self, position: usize) {
        if position == ALL {
            let all = self.count() == self.threads.len();
            self.threads.iter_mut().for_each(|(_, on)| *on = !all);
        } else if let Some((_, on)) = self.threads.get_mut(position - 1) {
            *on = !*on;
            self.list.select(position - 1);
        }
    }

    fn done(&self) -> Flow {
        let chosen = self.threads.iter().filter(|(_, on)| *on);
        let chosen: Vec<_> = chosen.map(|(t, _)| t.clone()).collect();
        if chosen.is_empty() {
            return Flow::Stay;
        }
        let (root, url) = (self.root.clone(), self.url.clone());
        Flow::then(move |app| {
            app.hand_comments(root, &url, &chosen);
            Ok(true)
        })
    }
}

impl Overlay for Pick {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let most = (self.threads.len() as u16)
            .saturating_mul(2)
            .saturating_add(6);
        let (width, height) = (a.width.min(88), a.height.min(most.clamp(10, 26)));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        let border = Block::bordered().border_style(Style::new().fg(p.mint));
        f.render_widget(border.bg(p.side), outer);
        let r = inset(outer, 2, 1);
        row(f, r, 0, "Comments for an agent".fg(p.mint).bold());
        let count = format!("{} of {}", self.count(), self.threads.len());
        row(f, r, 0, Line::from(count.fg(p.muted)).right_aligned());
        let body = Rect {
            y: r.y + 2,
            height: r.height.saturating_sub(4),
            ..r
        };
        let shown = usize::from(body.height / 2).max(1);
        let first = self.list.first(self.threads.len(), shown);
        let rows = self.threads.iter().enumerate().skip(first).take(shown);
        for (n, (i, (thread, on))) in rows.enumerate() {
            let line = Rect {
                y: body.y + 2 * n as u16,
                height: 2,
                ..body
            };
            let here = i == self.list.index;
            if here {
                paint(f, line, p.selected);
            }
            let lines = context(thread);
            let mark = if *on { "☑ " } else { "☐ " };
            let ink = if here { p.mint } else { p.text };
            let place = fit(&lines[0], line.width.saturating_sub(2));
            row(f, line, 0, Line::from(vec![mark.fg(ink), place.fg(ink)]));
            if lines.len() > 1 {
                let said = lines.last().map_or("", String::as_str);
                let said = crate::ui::document::beginning(said, line.width.saturating_sub(2));
                row(f, cut(line, 2, line.width), 1, said.fg(p.muted));
            }
            layout.add(line, Action::Choice(i + 1));
        }
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let hint = keys::ALL.key();
        let size = (hint.width() + 7) as u16;
        let all = Action::Choice(ALL);
        layout.shortcut(f, cut(bar, 13, size), &hint, "All", false, all);
        let some = self.count() > 0;
        let next = cut(bar, bar.width.saturating_sub(16), 16);
        layout.shortcut(f, next, "Enter", "Next…", some, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        match event {
            Event::Key(k) => match k.code {
                Key::Esc => return Ok(Flow::Close),
                Key::Char('c') if k.modifiers.contains(Mod::CONTROL) => return Ok(Flow::Close),
                Key::Enter => return Ok(self.done()),
                _ if keys::CHECK.pressed(&k) => self.turn(self.list.index + 1),
                _ if keys::ALL.pressed(&k) => self.turn(ALL),
                _ => {
                    self.list.key(&k, self.threads.len(), 5);
                }
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.list.scroll(-1),
                MouseEventKind::ScrollDown => self.list.scroll(1),
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Cancel) => return Ok(Flow::Close),
                        Some(Action::Submit) => return Ok(self.done()),
                        Some(Action::Choice(i)) => self.turn(i),
                        _ => {}
                    }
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
