//! The links of a document, to click or to choose from a list by keyboard.
use crate::{
    Action, App,
    app::FileAction,
    files::{
        Place,
        link::{self, Destination},
    },
    overlay::{Flow, Overlay},
    theme,
    ui::{ClearOverlay, Layout, inset},
    widgets::{Finder, Reply},
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};

pub struct Dialog {
    tab: usize,
    finder: Finder,
}

impl Dialog {
    pub fn open(app: &App, tab: usize) -> Option<Self> {
        let links = app.file_preview(tab)?.links().iter();
        let rows = links.map(|link| {
            if link.text.trim() == link.target {
                link.target.clone()
            } else {
                format!("{} · {}", link.text.trim(), link.target)
            }
        });
        Some(Self {
            tab,
            finder: Finder::new(rows.collect()),
        })
    }

    fn follow(&self, link: usize) -> Flow {
        let tab = self.tab;
        Flow::then(move |app| app.follow_link(tab, link).map(|_| true))
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        layout.targets.clear();
        let p = theme::get();
        let a = f.area();
        let (width, height) = (a.width.min(90), a.height.min(24));
        let dialog = Rect::new(a.x + (a.width - width) / 2, a.y, width, height);
        f.render_widget(ClearOverlay, dialog);
        let block = Block::bordered()
            .title(" Links ")
            .border_style(Style::new().fg(p.mint));
        f.render_widget(block.bg(p.side), dialog);
        // The dialog puts the tab in when a row is clicked.
        let action = |link| Action::Files(FileAction::Link(0, link));
        self.finder.draw(f, layout, inset(dialog, 2, 1), action);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        if self.finder.event(&event) == Reply::Handled {
            return Ok(Flow::Stay);
        }
        Ok(match event {
            Event::Key(key) => match (key.code, self.finder.selected()) {
                (Key::Esc, _) => Flow::Close,
                (Key::Enter, Some(link)) => self.follow(link),
                _ => Flow::Stay,
            },
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    Some(Action::Files(FileAction::Link(_, link))) => self.follow(link),
                    _ => Flow::Close,
                }
            }
            _ => Flow::Stay,
        })
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

impl App {
    /// Follow a link of the document in tab `index`.
    pub fn follow_link(&mut self, index: usize, link: usize) -> Result<(), String> {
        let Some(file) = self.file_preview(index) else {
            return Ok(());
        };
        // The file can have changed since the links were drawn.
        let Some(link) = file.links().get(link) else {
            return Ok(());
        };
        let root = self.current().files.root();
        let missing = |part: &str| format!("Not found · #{part}");
        match link::resolve(root, file.path(), &link.target)? {
            Destination::Web(url) => self.browse(&url),
            Destination::Here(part) => {
                let mut found = false;
                self.adjust_file(index, |file| found = file.show_anchor(&part));
                found.then_some(()).ok_or_else(|| missing(&part))
            }
            Destination::File(path, part) => {
                let part = part.unwrap_or_default();
                let line = link::line(&part);
                self.open_file(&path, line.map(Place::line))?;
                let file = self.current().files.preview();
                if part.is_empty() || line.is_some() || file.is_some_and(|f| f.show_anchor(&part)) {
                    return Ok(());
                }
                Err(missing(&part))
            }
        }
    }
}

#[cfg(test)]
mod tests;
