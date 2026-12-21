use std::{
    io,
    net::Shutdown,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers as Mod, MouseEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier},
    widgets::Clear,
};
use subline_terminal_proto::{
    self as wire, Act, Modes, Notice, Request, Screen, SessionId, Size, Stream, Target, flags,
};
use unicode_width::UnicodeWidthStr;

mod mouse;

#[derive(Default)]
pub struct Live {
    screen: Option<Screen>,
    link: Option<Link>,
    pointer: mouse::Pointer,
}

struct Link {
    socket: Stream,
    size: Size,
    requests: SyncSender<Request>,
    events: Receiver<Result<Notice, String>>,
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

fn error(e: io::Error) -> String {
    e.to_string()
}

fn receive(socket: &mut Stream) -> Result<Notice, String> {
    match wire::read(socket).map_err(error)? {
        Some(Notice::Error(e)) => Err(e.chars().filter(|c| !c.is_control()).collect()),
        Some(Notice::Exited(_)) => Err("Session ended".into()),
        Some(n) => Ok(n),
        None => Err("Disconnected".into()),
    }
}

fn connect() -> Result<Stream, String> {
    crate::sessions::connect().map_err(error)
}

fn size(area: Rect) -> Size {
    Size {
        cols: area.width.max(1),
        rows: area.height.max(1),
        cell_width: 0,
        cell_height: 0,
    }
}

impl Link {
    fn start(socket: Stream, size: Size) -> Result<Self, String> {
        socket.set_read_timeout(None).map_err(error)?;
        let mut reader = socket.try_clone().map_err(error)?;
        let mut writer = socket.try_clone().map_err(error)?;
        let (tx, events) = mpsc::sync_channel(16);
        let (requests, rx) = mpsc::sync_channel::<Request>(256);
        thread::spawn(move || {
            loop {
                let event = receive(&mut reader);
                let failed = event.is_err();
                if tx.send(event).is_err() || failed {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for request in rx {
                if wire::write(&mut writer, &request).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(Shutdown::Both);
        });
        Ok(Self {
            socket,
            size,
            requests,
            events,
        })
    }

    fn send(&self, request: Request) -> Result<(), String> {
        self.requests.try_send(request).map_err(|e| e.to_string())
    }
}

fn update(screen: &mut Option<Screen>, notice: Notice) -> Result<bool, String> {
    match notice {
        Notice::Screen(full) => *screen = Some(full),
        Notice::Rows(rows) => {
            if !screen.as_mut().is_some_and(|s| s.apply(rows)) {
                return Err("Invalid screen update".into());
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

impl Live {
    pub fn disconnect(&mut self) {
        *self = Self::default();
    }

    pub fn preview(id: u64, rows: u16) -> Result<Screen, String> {
        let mut socket = connect()?;
        let peek = Request::Session(Target::Id(SessionId(id)), Act::Peek { offset: 0, rows });
        wire::write(&mut socket, &peek).map_err(error)?;
        match receive(&mut socket)? {
            Notice::Peek {
                screen: Some(screen),
                ..
            } => Ok(screen),
            _ => Err("Session unavailable".into()),
        }
    }

    pub fn set_preview(&mut self, screen: Screen) -> bool {
        if self.link.is_some() || self.screen.as_ref() == Some(&screen) {
            return false;
        }
        self.screen = Some(screen);
        true
    }

    pub fn attach(&mut self, id: u64, area: Rect) -> Result<(), String> {
        self.disconnect();
        let mut socket = connect()?;
        let size = size(area);
        wire::write(&mut socket, &Request::List).map_err(error)?;
        let Notice::Sessions(list) = receive(&mut socket)? else {
            return Err("Missing session list".into());
        };
        let name = list
            .into_iter()
            .find(|s| {
                s.id == SessionId(id)
                    && s.ended.is_none()
                    && !crate::sessions::is_workbench(&s.name, s.program.as_deref())
            })
            .ok_or("Session unavailable")?
            .name;
        wire::write(
            &mut socket,
            &Request::Attach {
                name: name.clone(),
                size,
            },
        )
        .map_err(error)?;
        if !matches!(receive(&mut socket)?, Notice::Attached { name: actual } if actual == name) {
            return Err("Attach failed".into());
        }

        // Attach takes a name. Recheck its ID before making input available.
        wire::write(&mut socket, &Request::List).map_err(error)?;
        let mut screen = None;
        loop {
            match receive(&mut socket)? {
                Notice::Sessions(list) => {
                    if !list.iter().any(|s| {
                        s.id == SessionId(id)
                            && s.name == name
                            && s.ended.is_none()
                            && !crate::sessions::is_workbench(&s.name, s.program.as_deref())
                    }) {
                        return Err("Session changed while attaching".into());
                    }
                    break;
                }
                notice => {
                    update(&mut screen, notice)?;
                }
            }
        }
        self.link = Some(Link::start(socket, size)?);
        self.screen = screen;
        Ok(())
    }

    pub fn poll(&mut self, area: Rect) -> Result<bool, String> {
        let Some(link) = &mut self.link else {
            return Ok(false);
        };
        let next = size(area);
        if next != link.size && !area.is_empty() {
            link.send(Request::Resize(next))?;
            link.size = next;
        }
        let mut changed = false;
        // Bound each pass even when the program continuously redraws.
        for _ in 0..64 {
            match link.events.try_recv() {
                Ok(event) => {
                    changed |= update(&mut self.screen, event?)?;
                    if !self.screen.as_ref().is_some_and(|s| s.modes.mouse) {
                        self.pointer = mouse::Pointer::default();
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err("Disconnected".into()),
            }
        }
        Ok(changed)
    }

    pub fn mouse(&mut self, event: MouseEvent, area: Rect) -> Result<bool, String> {
        let (Some(link), Some(screen)) = (&self.link, &self.screen) else {
            return Ok(false);
        };
        let rows = screen.rows.saturating_sub(screen.above);
        let Some(bytes) = self
            .pointer
            .encode(event, area, screen.cols, rows, screen.modes)
        else {
            return Ok(false);
        };
        link.send(Request::Input(bytes))?;
        Ok(true)
    }

    pub fn input(&mut self, event: Event) -> Result<(), String> {
        let link = self.link.as_ref().ok_or("Not attached")?;
        let modes = self.screen.as_ref().map(|s| s.modes).unwrap_or_default();
        if let Some(text) = encode(event, modes) {
            link.send(Request::Input(text.into_bytes()))?;
        }
        Ok(())
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let Some(s) = &self.screen else { return };
        let area = area.intersection(frame.area());
        frame.render_widget(Clear, area);
        let top = s.above.max(s.rows.saturating_sub(area.height));
        let rows = s.cells.chunks(s.cols.max(1) as usize).skip(top as usize);
        let mut symbol = String::new();
        for (y, row) in (area.top()..area.bottom()).zip(rows) {
            for (x, cell) in (area.left()..area.right()).zip(row) {
                if cell.flags & (flags::WIDE_SPACER | flags::HIDDEN) != 0
                    || cell.c == wire::IMAGE_CELL
                {
                    continue;
                }
                symbol.clear();
                symbol.push(cell.c);
                if let Some(extra) = &cell.extra {
                    symbol.push_str(extra);
                }
                let width = if cell.flags & flags::WIDE != 0 { 2 } else { 1 };
                if symbol.chars().any(char::is_control)
                    || symbol.width() != width
                    || width > (area.right() - x) as usize
                {
                    continue;
                }
                let out = &mut frame.buffer_mut()[(x, y)];
                out.set_symbol(&symbol)
                    .set_fg(color(cell.fg))
                    .set_bg(color(cell.bg));
                for (flag, modifier) in [
                    (flags::BOLD, Modifier::BOLD),
                    (flags::DIM, Modifier::DIM),
                    (flags::INVERSE, Modifier::REVERSED),
                    (flags::ITALIC, Modifier::ITALIC),
                    (
                        flags::UNDERLINE
                            | flags::DOUBLE_UNDERLINE
                            | flags::UNDERCURL
                            | flags::DOTTED_UNDERLINE
                            | flags::DASHED_UNDERLINE,
                        Modifier::UNDERLINED,
                    ),
                    (flags::STRIKEOUT, Modifier::CROSSED_OUT),
                ] {
                    if cell.flags & flag != 0 {
                        out.modifier.insert(modifier);
                    }
                }
            }
        }
        let c = s.cursor;
        if self.link.is_some()
            && c.visible
            && c.col < area.width
            && c.row >= top
            && c.row - top < area.height
        {
            frame.set_cursor_position((area.x + c.col, area.y + (c.row - top)));
        }
    }
}

fn color(c: wire::Color) -> Color {
    match c {
        wire::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
        wire::Color::Indexed(i) => Color::Indexed(i),
        _ => Color::Reset,
    }
}

fn encode(event: Event, modes: Modes) -> Option<String> {
    use KeyCode::*;
    if let Event::Paste(text) = event {
        let mut text = text.replace("\r\n", "\r").replace('\n', "\r");
        text.retain(|c| !c.is_control() || matches!(c, '\r' | '\t'));
        return Some(if modes.bracketed_paste {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        });
    }
    let Event::Key(key) = event else { return None };
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = key.modifiers.contains(Mod::CONTROL);
    let alt = key.modifiers.contains(Mod::ALT);
    let shift = key.modifiers.contains(Mod::SHIFT);
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let ch = match key.code {
        Char(c) if ctrl => match c.to_ascii_uppercase() {
            ' ' | '2' => '\0',
            '3'..='7' => (c as u8 - b'3' + 27) as char,
            '/' => '\x1f',
            '?' | '8' => '\x7f',
            '@'..='_' => (c as u8 & 31) as char,
            _ => return None,
        },
        Char(c) => c,
        Null => '\0',
        Enter => '\r',
        Backspace if ctrl => '\x08',
        Backspace => '\x7f',
        Tab if !shift => '\t',
        Esc => '\x1b',
        Tab | BackTab => return Some("\x1b[Z".into()),
        code => {
            let (number, end) = match code {
                Up => (1, 'A'),
                Down => (1, 'B'),
                Right => (1, 'C'),
                Left => (1, 'D'),
                Home => (1, 'H'),
                End => (1, 'F'),
                Insert => (2, '~'),
                Delete => (3, '~'),
                PageUp => (5, '~'),
                PageDown => (6, '~'),
                F(n @ 1..=4) => (1, (b'P' + n - 1) as char),
                F(n @ 5..=12) => ([15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize], '~'),
                _ => return None,
            };
            return Some(if modifier > 1 {
                format!("\x1b[{number};{modifier}{end}")
            } else if end == '~' {
                format!("\x1b[{number}~")
            } else if modes.app_cursor || matches!(code, F(_)) {
                format!("\x1bO{end}")
            } else {
                format!("\x1b[{end}")
            });
        }
    };
    Some(if alt {
        format!("\x1b{ch}")
    } else {
        ch.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    #[test]
    fn keys_and_paste_respect_terminal_modes() {
        let modes = Modes {
            app_cursor: true,
            bracketed_paste: true,
            ..Modes::default()
        };
        let key = |code, mods| encode(Event::Key(KeyEvent::new(code, mods)), modes).unwrap();
        assert_eq!(key(KeyCode::Up, Mod::NONE), "\x1bOA");
        assert_eq!(key(KeyCode::Left, Mod::CONTROL), "\x1b[1;5D");
        assert_eq!(key(KeyCode::Char('C'), Mod::CONTROL), "\x03");
        assert_eq!(key(KeyCode::Char('/'), Mod::CONTROL), "\x1f");
        assert_eq!(key(KeyCode::Null, Mod::NONE), "\0");
        assert_eq!(key(KeyCode::Char('가'), Mod::ALT), "\x1b가");
        let paste = Event::Paste("a\r\nb\x1b[201~".into());
        assert_eq!(encode(paste, modes).unwrap(), "\x1b[200~a\rb[201~\x1b[201~");
    }
}
