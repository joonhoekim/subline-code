//! The search line above a record. The record stays in view below it.
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    theme,
    ui::{ClearOverlay, Layout, cut, paint, strip},
    widgets::{Refused, TextField},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{Frame, style::Stylize};
use std::path::PathBuf;

use crate::app::ReadAction;

pub struct Find {
    path: PathBuf,
    text: TextField,
}

impl Find {
    pub fn new(path: PathBuf, query: &str) -> Self {
        Self {
            path,
            text: query.into(),
        }
    }

    fn search(&self, app: &mut App, back: bool) -> Flow {
        if let Some(view) = app.transcripts.get_mut(&self.path) {
            let query = self.text.to_lowercase();
            if query != view.query {
                view.restart(query);
            }
            view.find(back);
        }
        Flow::Stay
    }

    fn close(&self, app: &mut App) -> Flow {
        if let Some(view) = app.transcripts.get_mut(&self.path) {
            view.stop();
        }
        Flow::Close
    }
}

impl Overlay for Find {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        layout.targets.clear();
        let line = strip(layout.body, 0);
        f.render_widget(ClearOverlay, line);
        paint(f, line, p.selected);
        f.render_widget(" Find ".bold().fg(p.mint), cut(line, 0, 6));
        let end = line.width.saturating_sub(9);
        self.text
            .draw(f, cut(line, 6, end.saturating_sub(7)), true, p.text);
        let step = |back| Action::Read(ReadAction::Find(back));
        layout.button(f, cut(line, end, 3), "↑", false, step(true));
        layout.button(f, cut(line, end + 3, 3), "↓", false, step(false));
        layout.button(f, cut(line, end + 6, 3), "×", false, Action::Cancel);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let refused = |e: Refused| match e {
            Refused::Control => "Search for text on one line".to_owned(),
            Refused::TooLong => "The search text is too long".to_owned(),
        };
        Ok(match event {
            Event::Key(k) => match k.code {
                Key::Esc => self.close(app),
                Key::Char('c') if k.modifiers.contains(Mod::CONTROL) => self.close(app),
                Key::Enter if k.modifiers.contains(Mod::SHIFT) => self.search(app, false),
                Key::Enter | Key::Up => self.search(app, true),
                Key::Down => self.search(app, false),
                _ => {
                    self.text.key(&k).map_err(refused)?;
                    Flow::Stay
                }
            },
            Event::Paste(text) => {
                self.text.insert(text.trim()).map_err(refused)?;
                Flow::Stay
            }
            Event::Mouse(m) => {
                let delta = match m.kind {
                    MouseEventKind::ScrollUp => -3,
                    MouseEventKind::ScrollDown => 3,
                    MouseEventKind::Down(MouseButton::Left) => {
                        return Ok(match app.layout.hit((m.column, m.row).into()) {
                            Some(Action::Read(ReadAction::Find(back))) => self.search(app, back),
                            Some(Action::Cancel) => self.close(app),
                            _ => Flow::Stay,
                        });
                    }
                    _ => return Ok(Flow::Stay),
                };
                if let Some(view) = app.transcripts.get_mut(&self.path) {
                    view.scroll(delta);
                }
                Flow::Stay
            }
            _ => Flow::Stay,
        })
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
