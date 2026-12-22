//! Text selected in a file, a document or a diff: copy it, or send it to a
//! session with the place it is from.
use super::*;

use crate::{
    files::Preview,
    notes::Side,
    sessions::reorders,
    typing::{Choose, LIMIT},
    ui::{ClearOverlay, Layout, cut, inset, row, strip},
};
use crossterm::event::{MouseButton, MouseEventKind};
use overlay::{Flow, Overlay};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};
use std::path::Path;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SelectionAction {
    /// Extend a selection of whole lines in the open file.
    Lines(i32),
    Clear,
    Copy(usize),
    Send(usize),
    // The dialog that offers these handles them.
    Session(usize),
    Deliver,
    CopyText,
    Close,
}

/// The active tab, when its file can be selected in with the keyboard.
fn file(app: &App) -> Option<usize> {
    let tab = shows(app)?;
    let ready = !app.focus_right && !app.attached;
    (ready && app.file_preview(tab).is_some()).then_some(tab)
}

/// The active tab, when it shows a file or a diff.
fn shows(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    let tab = w.active?;
    let page = &w.tabs.get(tab)?.page;
    (matches!(page, Page::File(_)) || page.target().is_some()).then_some(tab)
}

/// Esc goes to the overview only when there is no selection to drop.
pub fn clears(app: &App) -> bool {
    let marked = |tab: usize| app.file_preview(tab).is_some_and(Preview::has_selection);
    file(app).is_some_and(marked) && app.current().marked.is_empty()
}

pub const UP: Command = Command {
    id: "selection.up",
    name: "Select lines up",
    place: Place::Window,
    bindings: &[alt_key(Key::Up, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| file(app).map(|_| Action::Selection(SelectionAction::Lines(-1))),
    available: |_| false,
};
pub const DOWN: Command = Command {
    id: "selection.down",
    name: "Select lines",
    place: Place::Window,
    bindings: &[alt_key(Key::Down, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| file(app).map(|_| Action::Selection(SelectionAction::Lines(1))),
    available: |app| file(app).is_some(),
};
pub const CLEAR: Command = Command {
    id: "selection.clear",
    name: "Clear selection",
    place: Place::Window,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| clears(app).then_some(Action::Selection(SelectionAction::Clear)),
    available: clears,
};
pub const COPY: Command = Command {
    id: "selection.copy",
    name: "Copy selection",
    place: Place::Window,
    bindings: &[char('Y')],
    help: HelpRow::Row(
        &["selection.copy", "selection.send"],
        "Copy selected text / send it to a session",
    ),
    action: |app| shows(app).map(|i| Action::Selection(SelectionAction::Copy(i))),
    available: |app| shows(app).is_some_and(|i| app.selection(i).is_some()),
};
pub const SEND: Command = Command {
    id: "selection.send",
    name: "Send to session…",
    place: Place::Window,
    bindings: &[char('H')],
    help: HelpRow::Shared,
    action: |app| shows(app).map(|i| Action::Selection(SelectionAction::Send(i))),
    available: |app| shows(app).is_some_and(|i| app.selection(i).is_some()),
};

/// Selected text and where it is in the worktree.
#[derive(Debug, PartialEq)]
pub struct Selection {
    path: PathBuf,
    first: usize,
    last: usize,
    old: bool,
    text: Vec<String>,
}

impl Selection {
    /// What goes into the session. From another worktree the path is whole.
    fn message(&self, root: Option<&Path>) -> String {
        let path = root.map_or(self.path.clone(), |root| root.join(&self.path));
        let path = clean(&path.to_string_lossy());
        let lines = match self.first == self.last {
            true => self.first.to_string(),
            false => format!("{}-{}", self.first, self.last),
        };
        let old = match self.old {
            true => "  (removed code, numbered as before the change)",
            false => "",
        };
        let mut out = format!("{path}:{lines}{old}");
        for line in &self.text {
            out.push('\n');
            // What a terminal would not show as it is.
            let hidden = |c: char| c.is_control() && c != '\t' || reorders(c);
            out.push_str(format!("> {}", line.replace(hidden, "�")).trim_end());
        }
        out
    }
}

impl App {
    /// The selection of a tab. In a diff the line of the cursor is one.
    pub fn selection(&self, tab: usize) -> Option<Selection> {
        let w = self.current();
        if let Page::File(path) = &w.tabs.get(tab)?.page {
            let selected = self.file_preview(tab)?.selected()?;
            return Some(Selection {
                path: path.strip_prefix(&w.tree.root).unwrap_or(path).into(),
                first: selected.first,
                last: selected.last,
                old: false,
                text: selected.text,
            });
        }
        let place = self.view(tab)?.place()?;
        let first = place.line as usize;
        Some(Selection {
            path: place.path,
            first,
            last: first + place.code.len().max(1) - 1,
            old: place.side == Side::Old,
            text: place.code,
        })
    }

    fn need_selection(&self, tab: usize) -> Result<Selection, String> {
        let hint = "Select text first, with the mouse or Shift+↓";
        self.selection(tab).ok_or_else(|| hint.into())
    }
}

impl SelectionAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Lines(delta) => {
                if let Some(tab) = file(app) {
                    app.adjust_file(tab, |file| file.select_lines(delta));
                }
            }
            Self::Clear => {
                if let Some(file) = file(app).and_then(|i| app.file_preview(i)) {
                    file.clear_selection();
                }
            }
            Self::Copy(tab) => {
                let text = app.need_selection(tab)?.text.join("\n");
                context_menu::copy_bytes(text.as_bytes())?;
            }
            Self::Send(tab) => {
                let selection = app.need_selection(tab)?;
                // The dialog would lay out all of it for each frame.
                if selection.text.iter().map(|l| l.len() + 3).sum::<usize>() > LIMIT {
                    let limit = LIMIT / 1024;
                    return Err(format!(
                        "The selection is over {limit} KiB. Select less of it"
                    ));
                }
                let dialog = Dialog::new(app, selection);
                app.overlay.open(dialog);
            }
            Self::Session(_) | Self::Deliver | Self::CopyText | Self::Close => {}
        }
        Ok(())
    }
}

/// Choose the session. Enter is never typed after the text, so that the user
/// can add what to do with it.
struct Dialog {
    choose: Choose,
    selection: Selection,
    root: PathBuf,
    message: Result<String, String>,
}

impl Dialog {
    fn new(app: &App, selection: Selection) -> Self {
        let last = app.sent_to.as_deref();
        let choose = Choose::new(app, String::new(), last).everywhere(app);
        let mut dialog = Self {
            choose,
            selection,
            root: app.current().tree.root.clone(),
            message: Ok(String::new()),
        };
        dialog.compose();
        dialog
    }

    fn compose(&mut self) {
        let root = self.choose.elsewhere().then_some(&*self.root);
        self.choose.text = self.selection.message(root);
    }

    fn pick(&mut self, action: SelectionAction) -> Result<Flow, String> {
        self.message = Ok(String::new());
        match action {
            // What is on its way cannot be taken back.
            _ if self.choose.busy() => {}
            SelectionAction::Session(i) => {
                self.choose.list.index = i;
                self.compose();
            }
            SelectionAction::Deliver => self.choose.send(false)?,
            SelectionAction::CopyText => {
                context_menu::copy_bytes(self.choose.text.as_bytes())?;
                self.message = Ok("Copied".into());
            }
            SelectionAction::Close => return Ok(Flow::Close),
            _ => {}
        }
        Ok(Flow::Stay)
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(96), a.height.min(24));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        f.render_widget(
            Block::bordered()
                .title(" Send selection ")
                .border_style(Style::new().fg(p.mint))
                .bg(p.side),
            outer,
        );
        let area = inset(outer, 2, 1);
        let button = Action::Selection;
        let title = match &self.message {
            Ok(text) if text.is_empty() => "Paste into, without Enter".fg(p.mint).bold(),
            Ok(text) => clean(text).fg(p.mint),
            Err(text) => clean(text).fg(p.red),
        };
        let pick = |n| button(SelectionAction::Session(n));
        self.choose.draw(f, layout, area, pick, None);
        row(f, area, 0, title);
        let bar = strip(area, area.height - 1);
        let key = keys::send_text::COPY.key();
        for (x, width, key, label, action) in [
            (0, 11, "Esc", "Close", SelectionAction::Close),
            (
                12,
                7 + key.width() as u16,
                &key,
                "Copy",
                SelectionAction::CopyText,
            ),
        ] {
            layout.shortcut(f, cut(bar, x, width), key, label, false, button(action));
        }
        if !self.choose.sessions.is_empty() {
            let label = if self.choose.busy() {
                "Sending…"
            } else {
                "Send"
            };
            let place = cut(bar, bar.width - 16, 16);
            layout.shortcut(
                f,
                place,
                "Enter",
                label,
                true,
                button(SelectionAction::Deliver),
            );
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let action = match &event {
            Event::Key(key) => match key.code {
                Key::Up | Key::Down if !self.choose.busy() => {
                    let count = self.choose.sessions.len();
                    self.choose.list.key(key, count, 1);
                    self.compose();
                    None
                }
                Key::PageUp | Key::PageDown => {
                    let down = key.code == Key::PageDown;
                    self.choose.scroll(if down { 5 } else { -5 });
                    None
                }
                Key::Enter => Some(SelectionAction::Deliver),
                Key::Esc => Some(SelectionAction::Close),
                _ if keys::send_text::COPY.pressed(key) => Some(SelectionAction::CopyText),
                _ => None,
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Selection(action)) => Some(action),
                        _ => None,
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.choose.scroll(-3);
                    None
                }
                MouseEventKind::ScrollDown => {
                    self.choose.scroll(3);
                    None
                }
                _ => None,
            },
            _ => None,
        };
        let Some(action) = action else {
            return Ok(Flow::Stay);
        };
        self.pick(action).or_else(|error| {
            self.message = Err(error);
            Ok(Flow::Stay)
        })
    }

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        match self.choose.poll()? {
            Ok(name) => {
                let index = self.choose.list.index;
                let id = self.choose.sessions.get(index).map(|s| s.id);
                app.sent_to = Some(name);
                // The text waits there for the rest of the instruction.
                Some(match id {
                    Some(id) => {
                        Flow::then(move |app| app.act(Action::Sessions(SessionAction::Open(id))))
                    }
                    None => Flow::Close,
                })
            }
            Err(error) => {
                self.message = Err(error);
                Some(Flow::Stay)
            }
        }
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
