//! The links of a document, to click or to choose from a list by keyboard.
use crate::{
    Action, App,
    app::FileAction,
    files::{
        Place,
        link::{self, Destination},
    },
    overlay::{Flow, Overlay},
    sessions::clean,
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
use std::path::{Path, PathBuf};

pub struct Dialog {
    /// The document and its links when the list was made. An agent can write
    /// the file while the user chooses.
    document: PathBuf,
    tab: usize,
    /// None while a long document is being read.
    targets: Option<Vec<String>>,
    finder: Finder,
}

impl Dialog {
    pub fn open(app: &App, tab: usize) -> Option<Self> {
        let mut dialog = Self {
            document: app.file_preview(tab)?.path().to_owned(),
            tab,
            targets: None,
            finder: Finder::new(vec![]),
        };
        dialog.fill(app);
        Some(dialog)
    }

    /// False while there is nothing to show yet.
    fn fill(&mut self, app: &App) -> bool {
        let file = app.file_preview(self.tab);
        let file = file.filter(|file| file.path() == self.document);
        // Without the file there are no links any more.
        let Some(links) = file.map_or(Some(&[][..]), |file| file.links()) else {
            return false;
        };
        let rows = links.iter().map(|link| {
            if link.text.trim() == link.target {
                clean(&link.target)
            } else {
                clean(&format!("{} · {}", link.text.trim(), link.target))
            }
        });
        self.finder.replace(rows.collect());
        self.targets = Some(links.iter().map(|link| link.target.clone()).collect());
        true
    }

    fn follow(&self, link: usize) -> Flow {
        let target = self.targets.as_ref().and_then(|t| t.get(link));
        let Some(target) = target.cloned() else {
            return Flow::Stay;
        };
        let document = self.document.clone();
        Flow::then(move |app| app.follow_target(&document, &target).map(|_| true))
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
        if self.targets.is_none() {
            let text = "Reading…".fg(p.muted);
            f.render_widget(text, inset(dialog, 2, 1));
            return;
        }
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

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        (self.targets.is_none() && self.fill(app)).then_some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.targets.is_none()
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
        let Some(link) = file.links().and_then(|links| links.get(link)) else {
            return Ok(());
        };
        let (document, target) = (file.path().to_owned(), link.target.clone());
        self.follow_target(&document, &target)
    }

    fn follow_target(&mut self, document: &Path, target: &str) -> Result<(), String> {
        let missing = |part: &str| format!("Not found · #{part}");
        let root = self.current().files.root();
        let (path, part) = match link::resolve(root, document, target)? {
            Destination::Web(url) => return self.browse(&url),
            Destination::Here(part) => {
                self.open_file(document, None)?;
                let index = self.current().active.unwrap_or(0);
                let mut found = false;
                self.adjust_file(index, |file| found = file.show_anchor(&part));
                return found.then_some(()).ok_or_else(|| missing(&part));
            }
            Destination::File(path, part) => (path, part.unwrap_or_default()),
        };
        let line = link::line(&part);
        self.open_file(&path, line.map(Place::line))?;
        let file = self.current().files.preview();
        if part.is_empty() || line.is_some() || file.is_some_and(|f| f.show_anchor(&part)) {
            return Ok(());
        }
        Err(missing(&part))
    }
}

#[cfg(test)]
mod tests;
