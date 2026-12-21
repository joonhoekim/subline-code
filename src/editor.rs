//! File editing owns the terminal until the user returns to the workbench.
use crate::{sessions::clean, theme};
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode as Key, KeyEventKind, KeyModifiers as Mod, MouseButton, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use ratatui_textarea::{CursorMove, TextArea};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

pub struct Request {
    pub path: PathBuf,
    pub root: PathBuf,
    pub top: usize,
}

pub fn run(terminal: &mut DefaultTerminal, request: Request) -> io::Result<()> {
    if request.path.canonicalize()? != request.path || !request.path.is_file() {
        return Err(io::Error::other(
            "The file moved or is no longer a regular file",
        ));
    }
    let editor = match env::var("SLC_EDITOR") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => crate::setting("editor")
            .map_err(io::Error::other)?
            .unwrap_or_default(),
        Err(_) => return Err(io::Error::other("SLC_EDITOR must be valid UTF-8")),
    };
    if !matches!(editor.trim(), "" | "builtin") {
        return external(&request, &editor);
    }
    let mut editor = Editor::open(&request.path, request.top)?;
    loop {
        terminal.draw(|f| editor.draw(f))?;
        loop {
            let input = event::read()?;
            if !matches!(input, Event::Mouse(m) if m.kind == MouseEventKind::Moved) {
                if editor.handle(input) {
                    return Ok(());
                }
                break;
            }
        }
    }
}

fn command(request: &Request, setting: &str) -> io::Result<Command> {
    let words = subline_terminal_proto::program::command(setting);
    let Some((program, args)) = words.split_first() else {
        return Err(io::Error::other("Expected an editor command"));
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .arg(&request.path)
        .current_dir(&request.root);
    Ok(command)
}

fn external(request: &Request, setting: &str) -> io::Result<()> {
    let mut command = command(request, setting)?;
    execute!(
        io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        Show,
        LeaveAlternateScreen
    )?;
    disable_raw_mode()?;
    let result = command.status();
    enable_raw_mode()?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        Hide,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let status = result.map_err(|e| io::Error::other(format!("Cannot start editor · {e}")))?;
    if !status.success() {
        return Err(io::Error::other(format!("Editor exited with {status}")));
    }
    Ok(())
}

const LIMIT: u64 = 512 * 1024;

fn read(path: &Path) -> io::Result<(String, std::fs::Metadata)> {
    if path.canonicalize()? != path || !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("File path changed"));
    }
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::other("Use an external editor for linked files"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other(
            "Use an external editor for files over 512 KiB",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("Expected UTF-8 text"))?;
    Ok((text, meta))
}

#[derive(Clone, Copy)]
enum Action {
    Save,
    Close,
    Cancel,
    Discard,
}

struct Editor<'a> {
    path: &'a Path,
    original: String,
    newline: &'static str,
    area: TextArea<'a>,
    scrolled: Option<TextArea<'a>>,
    dirty: bool,
    confirm: bool,
    message: String,
    body: Rect,
    buttons: Vec<(Rect, Action)>,
}

impl<'a> Editor<'a> {
    fn open(path: &'a Path, top: usize) -> io::Result<Self> {
        let (original, _) = read(path)?;
        let newline = if original.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let lines: Vec<_> = original.split(newline).collect();
        if lines.len() > u16::MAX.into()
            || lines.iter().any(|line| {
                line.len() > u16::MAX.into() || line.chars().any(|c| c.is_control() && c != '\t')
            })
        {
            return Err(io::Error::other(
                "Use an external editor for binary data, mixed line endings or very long lines",
            ));
        }
        let mut area = TextArea::from(lines);
        let p = theme::get();
        area.set_style(Style::new().fg(p.text).bg(p.base));
        area.set_cursor_line_style(Style::new().bg(p.side));
        area.set_line_number_style(Style::new().fg(p.muted));
        area.set_cursor_style(Style::new().fg(p.base).bg(p.mint));
        area.set_selection_style(Style::new().bg(p.selected));
        area.move_cursor(CursorMove::Jump(top.min(u16::MAX as usize) as u16, 0));
        Ok(Self {
            path,
            original,
            newline,
            area,
            scrolled: None,
            dirty: false,
            confirm: false,
            message: String::new(),
            body: Rect::default(),
            buttons: Vec::new(),
        })
    }

    fn save(&mut self) -> io::Result<()> {
        let text = self.area.lines().join(self.newline);
        if text.len() as u64 > LIMIT {
            return Err(io::Error::other(
                "File exceeds the built-in editor limit of 512 KiB",
            ));
        }
        if text != self.original {
            let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
            temp.write_all(text.as_bytes())?;
            let (current, meta) = read(self.path)?;
            if current != self.original {
                return Err(io::Error::other(
                    "File changed on disk. Your edits are still open.",
                ));
            }
            let replacement = temp.as_file().metadata()?;
            if meta.mode() & 0o6200 != 0o200
                || replacement.uid() != meta.uid()
                || replacement.gid() != meta.gid()
            {
                return Err(io::Error::other(
                    "Use an external editor for protected files",
                ));
            }
            temp.as_file().set_permissions(meta.permissions())?;
            temp.as_file().sync_all()?;
            temp.persist(self.path)?;
            self.original = text;
        }
        self.dirty = false;
        self.message = "Saved".into();
        Ok(())
    }

    fn action(&mut self, action: Action) -> bool {
        match action {
            Action::Save => match self.save() {
                Ok(()) => return self.confirm,
                Err(e) => {
                    self.message = clean(&e.to_string());
                    self.confirm = false;
                }
            },
            Action::Close => {
                if !self.dirty || self.area.lines().join(self.newline) == self.original {
                    return true;
                }
                self.confirm = true;
            }
            Action::Cancel => self.confirm = false,
            Action::Discard => return true,
        }
        false
    }

    fn handle(&mut self, input: Event) -> bool {
        use Action::*;
        match input {
            Event::Key(k) if k.kind == KeyEventKind::Release => (),
            Event::Mouse(m)
                if matches!(
                    m.kind,
                    MouseEventKind::Down(MouseButton::Left)
                        | MouseEventKind::Drag(MouseButton::Left)
                ) =>
            {
                let point = (m.column, m.row).into();
                let drag = matches!(m.kind, MouseEventKind::Drag(_));
                if !drag
                    && let Some((_, action)) = self.buttons.iter().find(|(r, _)| r.contains(point))
                {
                    return self.action(*action);
                }
                if !self.confirm && self.body.contains(point) {
                    let view = self.scrolled.as_ref().unwrap_or(&self.area);
                    let (y, x) = view.scroll_offset();
                    let row = y.saturating_add(m.row - self.body.y);
                    let col = x.saturating_add(
                        (m.column - self.body.x).saturating_sub(self.area.line_number_width()),
                    );
                    let pos = view.screen_to_data(row.into(), col.into());
                    self.scrolled = None;
                    if drag || m.modifiers.contains(Mod::SHIFT) {
                        if !self.area.is_selecting() {
                            self.area.start_selection();
                        }
                    } else {
                        self.area.cancel_selection();
                    }
                    self.area
                        .move_cursor(CursorMove::Jump(pos.0 as u16, pos.1 as u16));
                }
            }
            Event::Key(k) if k.code == Key::Esc => {
                return self.action(if self.confirm { Cancel } else { Close });
            }
            Event::Key(k) if k.modifiers.contains(Mod::CONTROL) && k.code == Key::Char('s') => {
                return self.action(Save);
            }
            Event::Key(k) if self.confirm => match k.code {
                Key::Char('s') => return self.action(Save),
                Key::Char('d') => return self.action(Discard),
                _ => (),
            },
            _ if self.confirm => (),
            Event::Key(k) => {
                self.scrolled = None;
                self.message.clear();
                self.dirty |= match (k.modifiers, k.code) {
                    (Mod::CONTROL, Key::Char('z')) => self.area.undo(),
                    (Mod::CONTROL, Key::Char('y')) => self.area.redo(),
                    (Mod::CONTROL, Key::Char('a')) => {
                        self.area.select_all();
                        false
                    }
                    (_, Key::Char(c)) if c.is_control() => false,
                    _ => self.area.input(k),
                };
            }
            Event::Paste(text) => {
                self.scrolled = None;
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
                {
                    self.message = "Paste contains control characters".into();
                } else {
                    self.message.clear();
                    self.dirty |= self.area.insert_str(text);
                }
            }
            Event::Mouse(m) if self.body.contains((m.column, m.row).into()) => {
                if matches!(
                    m.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) {
                    // The widget's scroll method moves its caret. Scroll a copy
                    // until the user clicks a new position or resumes typing.
                    let view = self.scrolled.get_or_insert_with(|| {
                        let mut view = self.area.clone();
                        view.cancel_selection();
                        view.set_cursor_style(Style::default());
                        view.set_cursor_line_style(Style::default());
                        view
                    });
                    view.scroll(if m.kind == MouseEventKind::ScrollUp {
                        (-3, 0)
                    } else {
                        (3, 0)
                    });
                    if view.scroll_offset() == self.area.scroll_offset() {
                        self.scrolled = None;
                    }
                }
            }
            _ => (),
        }
        false
    }

    fn draw(&mut self, f: &mut Frame) {
        let a = f.area();
        let p = theme::get();
        self.buttons.clear();
        self.body = Rect::default();
        f.render_widget(Block::new().bg(p.base).fg(p.text), a);
        if a.width < 32 || a.height < 4 {
            f.render_widget("Enlarge to edit", a);
            return;
        }
        let name = clean(&self.path.file_name().unwrap_or_default().to_string_lossy());
        let mark = if self.dirty { "●" } else { " " };
        let cursor = self.area.cursor();
        let header = Rect::new(0, 0, a.width, 1);
        f.render_widget(
            Line::from(format!(" {mark} {name}")).fg(p.mint).bold(),
            Rect {
                width: a.width.saturating_sub(14),
                ..header
            },
        );
        f.render_widget(
            Line::from(format!(" {}:{} ", cursor.0 + 1, cursor.1 + 1))
                .right_aligned()
                .fg(p.muted),
            header,
        );
        self.body = Rect::new(0, 1, a.width, a.height - 2);
        f.render_widget(self.scrolled.as_ref().unwrap_or(&self.area), self.body);
        let bar = Rect::new(0, a.height - 1, a.width, 1);
        f.render_widget(Block::new().bg(p.side), bar);
        let mut x = 0;
        let buttons: &[_] = if self.confirm {
            &[
                ("s Save", Action::Save),
                ("d Discard", Action::Discard),
                ("Esc Back", Action::Cancel),
            ]
        } else {
            &[("Ctrl+S Save", Action::Save), ("Esc Close", Action::Close)]
        };
        for &(text, action) in buttons {
            let width = text.len() as u16 + 2;
            let r = Rect::new(x, bar.y, width, 1);
            f.render_widget(Line::from(text).centered().fg(p.mint).bold(), r);
            self.buttons.push((r, action));
            x += width;
        }
        let note = if self.confirm {
            "Unsaved changes"
        } else {
            &self.message
        };
        let status = if usize::from(a.width - x) < note.len() {
            f.render_widget(Block::new().bg(p.side), header);
            header
        } else {
            Rect::new(x, bar.y, a.width - x, 1)
        };
        f.render_widget(Line::from(note).fg(p.gold), status);
    }
}

#[cfg(test)]
mod tests;
