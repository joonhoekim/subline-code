//! Write or change one note. The code stays visible above the text, and a
//! failure to save keeps what was typed.
use super::{
    Place, Side,
    message::message,
    store::{self, Answer, Op},
};
use crate::{
    Action, App,
    app::ReviewAction,
    diff::plain,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme, tree,
    ui::{ClearOverlay, Layout, cut, inset, row, strip},
    widgets::TextField,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use ratatui_textarea::{TextArea, WrapMode};
use std::{
    ops::RangeInclusive,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
};

enum About {
    Code(Place),
    /// Lines of a file, by number. Its text is read in the background.
    File {
        path: PathBuf,
        lines: TextField,
        text: Option<Vec<String>>,
        read: Receiver<Option<Vec<String>>>,
    },
    Note(u64, Place),
}

pub struct Form {
    about: About,
    root: PathBuf,
    text: TextArea<'static>,
    /// The keyboard is in the line numbers.
    numbers: bool,
    original: String,
    saving: Option<Receiver<Answer>>,
    /// Esc was pressed over unsaved text.
    leaving: bool,
    error: Option<String>,
}

impl Form {
    fn new(about: About, root: PathBuf, text: &str) -> Self {
        let mut area = TextArea::from(text.lines());
        area.move_cursor(ratatui_textarea::CursorMove::Bottom);
        area.move_cursor(ratatui_textarea::CursorMove::End);
        area.set_wrap_mode(WrapMode::WordOrGlyph);
        area.set_cursor_line_style(Style::default());
        area.set_placeholder_text("What should change here?");
        Self {
            about,
            root,
            original: area.lines().join("\n"),
            text: area,
            numbers: false,
            saving: None,
            leaving: false,
            error: None,
        }
    }

    pub fn code(root: PathBuf, place: Place) -> Self {
        Self::new(About::Code(place), root, "")
    }

    /// `lines` are the selected ones, or where the reader is. The numbers can
    /// be changed.
    pub fn file(root: PathBuf, path: PathBuf, lines: RangeInclusive<usize>) -> Self {
        let (send, read) = mpsc::channel();
        let (from, name) = (root.clone(), path.clone());
        thread::spawn(move || send.send(store::source(&from, &name)));
        let about = About::File {
            path,
            lines: if lines.start() == lines.end() {
                lines.start().to_string().into()
            } else {
                format!("{}-{}", lines.start(), lines.end()).into()
            },
            text: None,
            read,
        };
        Self::new(about, root, "")
    }

    pub fn edit(root: PathBuf, note: &super::Note) -> Self {
        let place = Place {
            path: note.path.clone(),
            side: note.side,
            line: note.line,
            code: note.code.clone(),
            above: vec![],
            below: vec![],
        };
        Self::new(About::Note(note.id, place), root, &note.text)
    }

    /// The code of the note, or why there is none yet.
    fn place(&self) -> Result<Place, String> {
        match &self.about {
            About::Code(place) | About::Note(_, place) => Ok(place.clone()),
            About::File {
                path, lines, text, ..
            } => {
                let text = text.as_ref().ok_or("Reading the file…")?;
                let range = numbers(lines).ok_or("Enter a line such as 12 or a range 12-15")?;
                if text.len() < *range.end() {
                    return Err(format!("The file has {} lines", text.len()));
                }
                let text: Vec<_> = text.iter().map(String::as_str).collect();
                let line = *range.start() as u32;
                let range = range.start() - 1..*range.end();
                Ok(Place::new(path.clone(), Side::New, line, &text, range))
            }
        }
    }

    fn typed(&self) -> String {
        self.text.lines().join("\n")
    }

    fn save(&mut self, app: &mut App) {
        if self.saving.is_some() {
            return;
        }
        self.leaving = false;
        let text = self.typed().trim_end().to_owned();
        let op = match (&self.about, self.place()) {
            (About::Note(id, _), _) => Op::Edit(*id, text),
            (_, Ok(place)) => Op::Add(place, text),
            (_, Err(error)) => {
                self.error = Some(error);
                return;
            }
        };
        self.error = None;
        self.saving = Some(app.notes.save(&self.root, op));
    }

    fn leave(&mut self) -> Flow {
        if self.leaving || self.typed().trim_end() == self.original.trim_end() {
            return Flow::Close;
        }
        self.leaving = true;
        Flow::Stay
    }

    fn key(&mut self, app: &mut App, key: crossterm::event::KeyEvent) -> Flow {
        let plain = !key
            .modifiers
            .intersects(Mod::SHIFT | Mod::ALT | Mod::CONTROL);
        match key.code {
            Key::Esc => return self.leave(),
            Key::Enter if plain => self.save(app),
            Key::Char('s') if key.modifiers.contains(Mod::CONTROL) => self.save(app),
            Key::Tab | Key::BackTab => {
                self.numbers = !self.numbers && matches!(self.about, About::File { .. })
            }
            _ => {
                self.leaving = false;
                self.error = None;
                match &mut self.about {
                    About::File { lines, .. } if self.numbers => {
                        let typing =
                            matches!(key.code, Key::Char(c) if !c.is_ascii_digit() && c != '-');
                        if !typing {
                            let _ = lines.key(&key);
                        }
                    }
                    _ if key.code == Key::Enter => self.text.insert_newline(),
                    // The widget would type the character itself.
                    _ if matches!(key.code, Key::Char(c) if c.is_control()) => {}
                    _ => {
                        self.text.input(key);
                    }
                }
            }
        }
        Flow::Stay
    }
}

fn numbers(text: &str) -> Option<RangeInclusive<usize>> {
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    let (from, to) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
    (from > 0 && from <= to).then_some(from..=to)
}

impl Overlay for Form {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let width = a.width.min(84);
        let height = a.height.min(20);
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        let title = match self.about {
            About::Note(..) => " Edit note ",
            _ => " Add note ",
        };
        f.render_widget(
            Block::bordered()
                .title(title)
                .border_style(Style::new().fg(p.mint))
                .bg(p.side),
            outer,
        );
        let area = inset(outer, 2, 1);
        let head = strip(area, 0);
        let place = self.place();
        let path = match &self.about {
            About::Code(place) | About::Note(_, place) => &place.path,
            About::File { path, .. } => path,
        };
        let path = clean(&path.to_string_lossy());
        if let About::File { lines, .. } = &self.about {
            row(f, head, 0, "Lines ".fg(p.muted));
            let field = cut(head, 6, 12);
            f.buffer_mut().set_style(field, Style::new().bg(p.selected));
            layout.add(field, Action::Review(ReviewAction::Lines));
            lines.draw(f, field, self.numbers, p.text);
            let name = tree::fit(&path, head.width.saturating_sub(20));
            row(f, cut(head, 20, head.width), 0, name.fg(p.mint).bold());
        } else if let Ok(place) = &place {
            let last = place.line + place.code.len() as u32 - 1;
            let lines = if last > place.line {
                format!(":{}-{last}", place.line)
            } else {
                format!(":{}", place.line)
            };
            let name = tree::fit(&path, head.width.saturating_sub(lines.len() as u16));
            row(f, head, 0, format!("{name}{lines}").fg(p.mint).bold());
        }
        // Leave most of the dialog to the text.
        let room = usize::from(area.height / 3).max(1);
        let mut used = 1;
        match &place {
            Ok(place) => {
                let hidden = place.code.len().saturating_sub(room);
                let shown = if hidden > 0 { room.max(2) - 1 } else { room };
                for line in place.code.iter().take(shown) {
                    let line = Line::from(vec!["▏".fg(p.rule), plain(line).fg(p.muted)]);
                    row(f, area, used, line);
                    used += 1;
                }
                if hidden > 0 && room > 1 {
                    let more = format!("▏… {} more lines", place.code.len() - shown);
                    row(f, area, used, more.fg(p.rule));
                    used += 1;
                }
            }
            Err(reason) => {
                row(f, area, used, reason.clone().fg(p.gold));
                used += 1;
            }
        }
        let bar = strip(area, area.height - 1);
        let body = Rect::new(
            area.x,
            area.y + used,
            area.width,
            (area.height - 1).saturating_sub(used + 1).max(1),
        );
        f.buffer_mut()
            .set_style(body, Style::new().bg(p.base).fg(p.text));
        layout.add(body, Action::Review(ReviewAction::Text));
        f.render_widget(&self.text, body);
        if !self.numbers && self.saving.is_none() {
            // An input method shows its text at the terminal's own cursor.
            let cursor = self.text.screen_cursor();
            let (top, left) = self.text.scroll_offset();
            let x = (cursor.col as u16).saturating_sub(left);
            let y = (cursor.row as u16).saturating_sub(top);
            f.set_cursor_position((
                body.x + x.min(body.width - 1),
                body.y + y.min(body.height - 1),
            ));
        }
        let notice = strip(area, area.height - 2);
        if self.leaving {
            row(
                f,
                notice,
                0,
                "Unsaved text. Esc again discards it.".fg(p.gold),
            );
        } else if let Some(error) = &self.error {
            row(f, notice, 0, clean(error).fg(p.red));
        } else if notice.y > body.y {
            row(
                f,
                notice,
                0,
                "Shift+Enter or Alt+Enter: new line".fg(p.muted),
            );
        }
        let label = if self.saving.is_some() {
            "Saving…"
        } else {
            "Save"
        };
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let save = cut(bar, bar.width - 16, 16);
        layout.shortcut(f, save, "Enter", label, true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        match event {
            Event::Key(key) => return Ok(self.key(app, key)),
            Event::Paste(text) => {
                self.leaving = false;
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if self.numbers {
                    self.error = Some("Type the line numbers".into());
                } else if self.typed().len() + text.len() > store::TEXT {
                    self.error = Some(format!("A note has at most {} KiB", store::TEXT / 1024));
                } else {
                    let keep = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
                    self.text
                        .insert_str(text.chars().filter(keep).collect::<String>());
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    Some(Action::Cancel) => return Ok(self.leave()),
                    Some(Action::Submit) => self.save(app),
                    Some(Action::Review(ReviewAction::Lines)) => self.numbers = true,
                    Some(Action::Review(ReviewAction::Text)) => self.numbers = false,
                    _ => {}
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::ScrollUp => self.text.scroll((-1, 0)),
            Event::Mouse(m) if m.kind == MouseEventKind::ScrollDown => self.text.scroll((1, 0)),
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if let About::File { text, read, .. } = &mut self.about
            && text.is_none()
            && let Ok(found) = read.try_recv()
        {
            match found {
                Some(lines) => *text = Some(lines),
                None => self.error = Some("Cannot read the file".into()),
            }
            return Some(Flow::Stay);
        }
        match self.saving.as_ref()?.try_recv() {
            Ok(Ok(_)) => Some(Flow::Close),
            Ok(Err(error)) => {
                (self.saving, self.error) = (None, Some(error));
                Some(Flow::Stay)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                (self.saving, self.error) = (None, Some("Could not save the note".into()));
                Some(Flow::Stay)
            }
        }
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

/// The text of the notes, for the clipboard and for sending.
pub fn compose(app: &App, ids: &[u64]) -> String {
    message(app.book().notes.iter().filter(|n| ids.contains(&n.id)))
}
