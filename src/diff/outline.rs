//! The files of a diff in a list: type to find one, Enter goes there.
use super::{Document, draw::letter};
use crate::{
    Action, App,
    app::ReviewAction,
    changes::load::Scope,
    notes::Book,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme,
    ui::{ClearOverlay, Layout, cut, inset, strip},
    widgets::{Finder, Reply},
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};
use std::path::PathBuf;

/// A list to pick one row from. What happens then is up to its opener.
pub struct Picker {
    title: String,
    finder: Finder,
    run: Run,
}

type Run = Box<dyn FnMut(&mut App, usize) -> Result<bool, String>>;

impl Picker {
    pub fn new(
        title: impl Into<String>,
        rows: Vec<String>,
        run: impl FnMut(&mut App, usize) -> Result<bool, String> + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            finder: Finder::new(rows),
            run: Box::new(run),
        }
    }

    pub fn replace(&mut self, rows: Vec<String>) {
        self.finder.replace(rows);
    }

    pub fn paint(&self, f: &mut Frame, layout: &mut Layout) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(90), a.height.min(26));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        f.render_widget(
            Block::bordered()
                .title(format!(" {} ", self.title))
                .border_style(Style::new().fg(p.mint))
                .bg(p.side),
            outer,
        );
        let area = inset(outer, 2, 1);
        let list = Rect {
            height: area.height - 1,
            ..area
        };
        self.finder
            .draw(f, layout, list, |i| Action::Review(ReviewAction::Pick(i)));
        let bar = strip(area, area.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let open = cut(bar, bar.width - 14, 14);
        layout.shortcut(f, open, "Enter", "Open", true, Action::Submit);
    }

    pub fn input(mut self: Box<Self>, app: &App, event: &Event) -> Input {
        let row = match event {
            Event::Key(k) if k.code == Key::Esc => return Input::Done(Flow::Close),
            Event::Key(k) if k.code == Key::Enter => self.finder.selected(),
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    Some(Action::Cancel) => return Input::Done(Flow::Close),
                    Some(Action::Submit) => self.finder.selected(),
                    Some(Action::Review(ReviewAction::Pick(i))) => Some(i),
                    _ => None,
                }
            }
            event => {
                let _: Reply = self.finder.event(event);
                None
            }
        };
        match row {
            Some(row) => Input::Done(Flow::then(move |app| (self.run)(app, row))),
            None => Input::Open(self),
        }
    }
}

pub enum Input {
    Open(Box<Picker>),
    Done(Flow),
}

/// The picker as a dialog of its own.
pub struct Files(Option<Box<Picker>>);

impl Files {
    /// A list of anything else about the diff.
    pub fn choose(
        title: &str,
        rows: Vec<String>,
        run: impl FnMut(&mut App, usize) -> Result<bool, String> + 'static,
    ) -> Self {
        Self(Some(Box::new(Picker::new(title, rows, run))))
    }

    pub fn new(document: &Document, scope: Option<&Scope>, book: &Book) -> Self {
        let files = document.files();
        let rows = files
            .iter()
            .map(|file| {
                let viewed = scope.is_some_and(|s| book.viewed(s, &file.path) == Some(file.hash));
                let notes = book.open().filter(|n| n.path == file.path).count();
                let notes = if notes > 0 {
                    format!("  ● {notes}")
                } else {
                    String::new()
                };
                // The end of a long row stays visible, so the name goes there.
                format!(
                    "{} {} +{} −{}{notes}  {}",
                    if viewed { "✓" } else { " " },
                    letter(file.status).0,
                    file.added,
                    file.removed,
                    clean(&file.path.to_string_lossy()),
                )
            })
            .collect();
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        let title = format!("{} files", files.len());
        Self(Some(Box::new(Picker::new(title, rows, move |app, row| {
            // By name, because the diff may have changed under the list.
            app.show_in_diff(&paths[row])?;
            Ok(true)
        }))))
    }
}

impl Overlay for Files {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        self.0.iter().for_each(|picker| picker.paint(f, layout));
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let Some(picker) = self.0.take() else {
            return Ok(Flow::Close);
        };
        Ok(match picker.input(app, &event) {
            Input::Open(picker) => {
                self.0 = Some(picker);
                Flow::Stay
            }
            Input::Done(flow) => flow,
        })
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
