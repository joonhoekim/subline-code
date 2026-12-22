//! Give a worktree a name to show and a note.
use super::{Edit, NAME, NOTE};
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    projects::Tree,
    sessions::clean,
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, paint, row, strip},
    widgets::TextField,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};
use std::path::PathBuf;

const FIELDS: [&str; 2] = ["Name", "Note"];

pub struct Dialog {
    root: PathBuf,
    /// What the list shows without a name.
    branch: String,
    fields: [TextField; 2],
    focus: usize,
}

impl Dialog {
    pub fn new(app: &App, tree: &Tree) -> Self {
        let text = |text: Option<&str>| TextField::from(clean(text.unwrap_or_default()));
        Self {
            root: tree.root.clone(),
            branch: clean(&tree.branch),
            fields: [
                text(app.labels.name(&tree.root)),
                text(app.labels.note(&tree.root)),
            ],
            focus: 0,
        }
    }

    fn insert(&mut self, text: &str) {
        let limit = [NAME, NOTE][self.focus];
        self.fields[self.focus].insert_clipped(text, limit);
    }

    fn save(&self, app: &mut App) -> Flow {
        let [name, note] = [0, 1].map(|i| self.fields[i].trim().to_owned());
        // The branch can change. A name that repeats it would then be wrong.
        let name = if name == self.branch {
            String::new()
        } else {
            name
        };
        app.labels.edit(&self.root, Edit::Text { name, note });
        Flow::Close
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(72), 10);
        let dialog = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, dialog);
        let border = Style::new().fg(p.mint);
        f.render_widget(Block::bordered().border_style(border).bg(p.side), dialog);
        let r = inset(dialog, 2, 1);
        row(f, r, 0, "Name and note".fg(p.mint).bold());
        let place = clean(&self.root.to_string_lossy());
        row(f, r, 1, fit(&place, r.width).fg(p.muted));
        for (i, title) in FIELDS.into_iter().enumerate() {
            let on = self.focus == i;
            let line = strip(r, 3 + i as u16);
            row(f, line, 0, title.fg(if on { p.mint } else { p.muted }));
            let field = cut(line, 6, line.width);
            paint(f, field, if on { p.rule } else { p.base });
            let inner = inset(field, 1, 0);
            if self.fields[i].is_empty() && i == 0 && !on {
                row(f, inner, 0, fit(&self.branch, inner.width).fg(p.muted));
            } else {
                self.fields[i].draw(f, inner, on, p.text);
            }
            layout.add(field, Action::Choice(i));
        }
        let hint = "Only here. The branch keeps its name.";
        row(f, r, 5, hint.fg(p.muted));
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let save = cut(bar, bar.width - 14, 14);
        layout.shortcut(f, save, "Enter", "Save", true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let action = match event {
            Event::Paste(text) => {
                self.insert(text.trim());
                None
            }
            Event::Key(k) => match k.code {
                Key::Esc => Some(Action::Cancel),
                Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    Some(Action::Cancel)
                }
                Key::Enter => Some(Action::Submit),
                Key::Tab | Key::BackTab | Key::Up | Key::Down => {
                    Some(Action::Choice(self.focus ^ 1))
                }
                Key::Char(c)
                    if self.fields[self.focus].len() + c.len_utf8() > [NAME, NOTE][self.focus] =>
                {
                    None
                }
                _ => {
                    // A key that is no text is of no use here.
                    let _ = self.fields[self.focus].key(&k);
                    None
                }
            },
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        Ok(match action {
            Some(Action::Cancel) => Flow::Close,
            Some(Action::Submit) => self.save(app),
            Some(Action::Choice(i)) => {
                self.focus = i.min(1);
                Flow::Stay
            }
            _ => Flow::Stay,
        })
    }

    fn outlives_session(&self) -> bool {
        true
    }
}
