use crate::theme::Theme;
use std::{
    io::{self, IsTerminal},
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
mod picture;

#[derive(Debug)]
pub enum Failure {
    Exited,
    Interrupted(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Interrupted(message)
    }
}

#[derive(Default)]
pub struct Live {
    screen: Option<Screen>,
    fitted: Option<Screen>,
    link: Option<Link>,
    pointer: mouse::Pointer,
    scroll_target: Option<usize>,
    web_buttons: bool,
    /// slt is around the workbench, on this machine or on another.
    in_slt: bool,
    relay: Option<wire::relay::Relay>,
    picture_child: Option<tempfile::NamedTempFile>,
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
        Some(n) => Ok(n),
        None => Err("Disconnected".into()),
    }
}

fn connect() -> Result<Stream, String> {
    crate::sessions::connect().map_err(error)
}

fn session_name(
    socket: &Stream,
    mut list: Vec<wire::SessionInfo>,
    id: u64,
    expected: Option<&str>,
) -> Result<String, Failure> {
    crate::sessions::exclude_workers(&mut list, &mut Default::default());
    let session = list
        .into_iter()
        .find(|s| s.id == SessionId(id))
        .ok_or_else(|| Failure::Interrupted("Session unavailable".into()))?;
    if session.ended.is_some() {
        return Err(Failure::Exited);
    }
    if crate::sessions::is_workbench(&session.name, session.program.as_deref()) {
        return Err(Failure::Interrupted("Session unavailable".into()));
    }
    // The saved program can exit between the last subscription update and a click.
    if let Some(expected) = expected {
        let actual = crate::ports::roots(socket, std::slice::from_ref(&session))
            .get(&id)
            .and_then(|process| process.identity());
        if actual.as_deref() != Some(expected) {
            return Err(Failure::Interrupted(
                "Restored program changed. Select a live session.".into(),
            ));
        }
    }
    Ok(session.name)
}

/// Width and height of a cell in pixels, if the terminal tells.
pub fn cell_size() -> Option<(u16, u16)> {
    let w = crossterm::terminal::window_size().ok()?;
    Some((
        w.width.checked_div(w.columns)?,
        w.height.checked_div(w.rows)?,
    ))
}

fn size(area: Rect) -> Size {
    let (cell_width, cell_height) = cell_size().unwrap_or_default();
    Size {
        cols: area.width.max(1),
        rows: area.height.max(1),
        cell_width,
        cell_height,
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
                let finished = matches!(event, Err(_) | Ok(Notice::Exited(_)));
                if tx.send(event).is_err() || finished {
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

// Shells that were already running at the time of an upgrade keep the old name.
fn subline_host(program: &str) -> bool {
    matches!(program, "subline-terminal" | wire::env::TERM_PROGRAM)
}

/// The longest address, in bytes, that each of its cells carries.
const LONG: usize = 2048;

fn in_slt() -> bool {
    let program = std::env::var("TERM_PROGRAM");
    io::stdout().is_terminal() && program.as_deref().is_ok_and(subline_host)
}

pub fn supports_web() -> bool {
    in_slt() && wire::remote::host().is_none()
}

/// Tell the terminal window that Ctrl+click on a file path is for the
/// workbench. Without this mark the window opens the path by itself.
pub fn take_paths(f: &mut Frame, at: Rect) {
    if in_slt()
        && let Some(cell) = f.buffer_mut().cell_mut(at.as_position())
    {
        paths_cell(cell);
    }
}

fn paths_cell(cell: &mut ratatui::buffer::Cell) {
    let symbol = cell.symbol().to_owned();
    linked_cell(cell, &symbol, 1, wire::links::PATHS_TAKEN);
}

/// Saved buttons can only refer to the local web cache.
pub fn web_cell(out: &mut ratatui::buffer::Cell, symbol: &str, width: u16, link: &str) {
    if wire::web_key(link).is_some() {
        linked_cell(out, symbol, width, link);
    }
}

/// A picture on this machine that slt can show beside its name.
pub fn image_cell(out: &mut ratatui::buffer::Cell, symbol: &str, width: u16, link: &str) {
    if wire::local_image_url(link).is_some() {
        linked_cell(out, symbol, width, link);
    }
}

/// A diff can start or end anywhere in a label. Each cell carries the validated link.
fn linked_cell(out: &mut ratatui::buffer::Cell, symbol: &str, width: u16, link: &str) {
    if let Some(width) = std::num::NonZeroU16::new(width) {
        out.set_symbol(&format!("\x1b]8;;{link}\x1b\\{symbol}\x1b]8;;\x1b\\"))
            .set_diff_option(ratatui::buffer::CellDiffOption::ForcedWidth(width));
    }
}

impl Live {
    fn follow_pictures(&mut self, folder: &std::path::Path, id: u64) -> io::Result<()> {
        let marker = tempfile::Builder::new()
            .prefix(&format!("child-{id}-"))
            .tempfile_in(folder)?;
        marker.as_file().try_lock_shared()?;
        self.picture_child = Some(marker);
        Ok(())
    }

    pub fn disconnect(&mut self) {
        *self = Self::default();
    }

    pub fn preview(id: u64, rows: u16, offset: usize) -> Result<Screen, String> {
        let mut socket = connect()?;
        let peek = Request::Session(Target::Id(SessionId(id)), Act::Peek { offset, rows });
        wire::write(&mut socket, &peek).map_err(error)?;
        match receive(&mut socket)? {
            Notice::Peek {
                screen: Some(screen),
                ..
            } => Ok(screen),
            _ => Err("Session unavailable".into()),
        }
    }

    /// Attached to the other end of the stream, with a screen that was read.
    #[cfg(test)]
    pub fn attached(screen: Screen) -> (Self, Stream) {
        let (socket, peer) = Stream::pair().unwrap();
        let size = Size {
            cols: screen.cols,
            rows: screen.rows,
            cell_width: 0,
            cell_height: 0,
        };
        let live = Self {
            link: Some(Link::start(socket, size).unwrap()),
            screen: Some(screen),
            ..Self::default()
        };
        (live, peer)
    }

    pub fn set_preview(&mut self, screen: Screen) -> bool {
        if self.link.is_some() || self.screen.as_ref() == Some(&screen) {
            return false;
        }
        self.screen = Some(screen);
        true
    }

    pub fn attach(&mut self, id: u64, area: Rect, expected: Option<&str>) -> Result<(), Failure> {
        self.disconnect();
        let mut socket = connect()?;
        let size = size(area);
        wire::write(&mut socket, &Request::List).map_err(error)?;
        let Notice::Sessions(list) = receive(&mut socket)? else {
            return Err(Failure::Interrupted("Missing session list".into()));
        };
        let name = session_name(&socket, list, id, expected)?;
        wire::write(
            &mut socket,
            &Request::Attach {
                name: name.clone(),
                size,
            },
        )
        .map_err(error)?;
        if !matches!(receive(&mut socket)?, Notice::Attached { name: actual } if actual == name) {
            return Err(Failure::Interrupted("Attach failed".into()));
        }

        // Attach takes a name. Recheck its ID before making input available.
        wire::write(&mut socket, &Request::List).map_err(error)?;
        let mut screen = None;
        loop {
            match receive(&mut socket)? {
                Notice::Sessions(list) => {
                    if session_name(&socket, list, id, expected)? != name {
                        return Err(Failure::Interrupted(
                            "Session changed while attaching".into(),
                        ));
                    }
                    break;
                }
                Notice::Exited(_) => return Err(Failure::Exited),
                notice => {
                    update(&mut screen, notice)?;
                }
            }
        }
        self.link = Some(Link::start(socket, size)?);
        // Kitty placeholders carry their image id in the foreground colour.
        self.web_buttons = supports_web();
        self.in_slt = in_slt();
        if self.web_buttons
            && let Some(host) = wire::env::own_session()
            && host != SessionId(id)
            && let Ok(folder) = wire::paths::picture_dir(host, true)
        {
            let _ = self.follow_pictures(&folder, id);
        }
        if self.web_buttons && !crossterm::style::Colored::ansi_color_disabled_memoized() {
            self.relay = Some(wire::relay::Relay::default());
        }
        self.fitted = screen.as_ref().and_then(|s| picture::fit(s, size));
        self.screen = screen;
        Ok(())
    }

    pub fn poll(&mut self, area: Rect) -> Result<bool, Failure> {
        let Some(link) = &mut self.link else {
            return Ok(false);
        };
        let mut changed = false;
        // Bound each pass even when the program continuously redraws.
        for _ in 0..64 {
            match link.events.try_recv() {
                Ok(Ok(Notice::Exited(_))) => return Err(Failure::Exited),
                Ok(Ok(notice @ Notice::Image { .. })) => {
                    if let (Some(relay), Some(screen)) = (
                        &mut self.relay,
                        self.fitted.as_ref().or(self.screen.as_ref()),
                    ) {
                        changed |= relay
                            .receive(screen, &notice, io::BufWriter::new(io::stdout().lock()))
                            .map_err(error)?;
                    }
                }
                Ok(event) => {
                    if update(&mut self.screen, event?)? {
                        self.fitted = self
                            .screen
                            .as_ref()
                            .and_then(|s| picture::fit(s, link.size));
                        changed = true;
                    }
                    if !self.screen.as_ref().is_some_and(|s| s.modes.mouse) {
                        self.pointer = mouse::Pointer::default();
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(Failure::Interrupted("Disconnected".into()));
                }
            }
        }
        if let (Some(relay), Some(screen)) = (
            &mut self.relay,
            self.fitted.as_ref().or(self.screen.as_ref()),
        ) {
            relay.request(screen, |request| link.requests.try_send(request).is_ok());
        }
        if !area.is_empty() && (area.width, area.height) != (link.size.cols, link.size.rows) {
            let next = size(area);
            link.send(Request::Resize(next))?;
            link.size = next;
        }
        if changed
            && let Some(screen) = &self.screen
            && self.scroll_target.is_some_and(|offset| {
                offset.min(screen.history) == screen.offset || screen.scrolled > 0
            })
        {
            self.scroll_target = None;
        }
        Ok(changed)
    }

    /// What is drawn, for finding links on it.
    pub fn screen(&self) -> Option<&Screen> {
        self.fitted.as_ref().or(self.screen.as_ref())
    }

    /// The first row of the screen that is drawn. A smaller area shows the end.
    pub fn top(&self, height: u16) -> usize {
        let top = |s: &Screen| s.above.max(s.rows.saturating_sub(height));
        self.screen().map_or(0, top) as usize
    }

    /// The row and column of the screen that `area` shows at `at`.
    pub fn cell(&self, area: Rect, at: ratatui::layout::Position) -> Option<(usize, usize)> {
        let screen = self.screen()?;
        let row = (at.y.checked_sub(area.y)? as usize) + self.top(area.height);
        let col = at.x.checked_sub(area.x)? as usize;
        let inside = area.contains(at) && row < screen.rows as usize && col < screen.cols as usize;
        inside.then_some((row, col))
    }

    pub fn history(&self) -> usize {
        self.screen.as_ref().map_or(0, |s| s.history)
    }

    pub fn mouse(&mut self, event: MouseEvent, area: Rect) -> Result<bool, String> {
        let (Some(link), Some(screen)) = (&self.link, &self.screen) else {
            return Ok(false);
        };
        let rows = screen.rows.saturating_sub(screen.above);
        if let Some(bytes) = self
            .pointer
            .encode(event, area, screen.cols, rows, screen.modes)
        {
            link.send(Request::Input(bytes))?;
            return Ok(true);
        }
        if screen.modes.mouse || !area.contains((event.column, event.row).into()) {
            return Ok(false);
        }
        let delta = match event.kind {
            crossterm::event::MouseEventKind::ScrollUp => 3,
            crossterm::event::MouseEventKind::ScrollDown => -3,
            _ => return Ok(false),
        };
        let current = self.scroll_target.unwrap_or(screen.offset);
        let offset = current.saturating_add_signed(delta).min(screen.history);
        if offset != current {
            link.send(Request::Scroll { offset, above: 0 })?;
            self.scroll_target = Some(offset);
        }
        Ok(true)
    }

    pub fn input(&mut self, event: Event, program: Option<&str>) -> Result<(), String> {
        let link = self.link.as_ref().ok_or("Not attached")?;
        let modes = self.screen.as_ref().map(|s| s.modes).unwrap_or_default();
        if let Some(text) = encode(event, modes, program) {
            if self
                .scroll_target
                .unwrap_or_else(|| self.screen.as_ref().map_or(0, |s| s.offset))
                > 0
            {
                link.send(Request::Scroll {
                    offset: 0,
                    above: 0,
                })?;
                self.scroll_target = Some(0);
            }
            link.send(Request::Input(text.into_bytes()))?;
        }
        Ok(())
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect, obscured: bool, palette: Theme) {
        let area = area.intersection(frame.area());
        frame.render_widget(Clear, area);
        frame.buffer_mut().set_style(
            area,
            ratatui::style::Style::new()
                .fg(palette.text)
                .bg(palette.base),
        );
        let Some(s) = self.screen() else {
            return;
        };
        let top = self.top(area.height) as u16;
        let rows = s.cells.chunks(s.cols.max(1) as usize).skip(top as usize);
        // Popups can cover part of an image or its colour-encoded ID.
        if !obscured && !s.images.is_empty() {
            for (idx, place) in wire::image::places(s) {
                let col = (idx % s.cols.max(1) as usize) as u16;
                let row = (idx / s.cols.max(1) as usize) as u16;
                if row < top
                    || row - top >= area.height
                    || col >= area.width
                    || s.cells[idx].flags & flags::HIDDEN != 0
                {
                    continue;
                }
                let out = &mut frame.buffer_mut()[(area.x + col, area.y + (row - top))];
                if let Some((symbol, fg)) = self.relay.as_ref().and_then(|r| r.cell(place)) {
                    out.set_symbol(&symbol)
                        .set_fg(color(fg, palette))
                        .set_bg(color(s.cells[idx].bg, palette));
                } else if place.row == 0 && place.col == 0 {
                    out.set_symbol("▧");
                }
            }
        }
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
                let bg = color(cell.bg, palette);
                let fg = if cell.fg == wire::Color::Foreground && cell.bg != wire::Color::Background
                {
                    // A program can supply a dark prompt background on a light theme.
                    contrast_ink(palette, bg)
                } else {
                    color(cell.fg, palette)
                };
                out.set_symbol(&symbol).set_fg(fg).set_bg(bg);
                if !obscured
                    && self.web_buttons
                    && let Some(link) = cell.link.and_then(|i| s.links.get(i as usize))
                    && (wire::web_key(link).is_some() || wire::local_image_url(link).is_some())
                {
                    linked_cell(out, &symbol, width as u16, link);
                }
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
                if width == 2 {
                    // A new wide glyph can cover the old lead cell. Keep the
                    // spacer's style so the diff also repaints an exposed blank.
                    let style = out.style();
                    frame.buffer_mut()[(x + 1, y)].set_style(style);
                }
            }
        }
        self.mark_addresses(frame, area, top as usize);
        let c = s.cursor;
        if !obscured
            && self.link.is_some()
            && c.visible
            && c.col < area.width
            && c.row >= top
            && c.row - top < area.height
        {
            frame.set_cursor_position((area.x + c.col, area.y + (c.row - top)));
        }
    }
}

impl Live {
    /// slt sees a Ctrl+click on an address first, and reads the rows of the workbench. One that
    /// reaches the pane's edge would open with its end missing or with the border in it, so its
    /// cells carry it whole. When its end is not on the screen, they say that it is no link.
    fn mark_addresses(&self, frame: &mut Frame, area: Rect, top: usize) {
        let Some(screen) = self.screen().filter(|_| self.in_slt) else {
            return;
        };
        for found in wire::links::at_edge(screen, area.width as usize) {
            // Every cell carries it, so a very long one is left to the workbench to open.
            let address = found
                .target
                .filter(|a| a.len() <= LONG && !a.contains(char::is_control));
            let link = address.as_deref().unwrap_or(wire::links::PATHS_TAKEN);
            for (row, col) in found.cells {
                let Some(row) = row.checked_sub(top) else {
                    continue;
                };
                if row >= area.height as usize || col >= area.width as usize {
                    continue;
                }
                let out = &mut frame.buffer_mut()[(area.x + col as u16, area.y + row as u16)];
                let (symbol, width) = (out.symbol().to_owned(), out.symbol().width());
                linked_cell(out, &symbol, width as u16, link);
            }
        }
    }
}

fn color(c: wire::Color, palette: Theme) -> Color {
    match c {
        wire::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
        wire::Color::Indexed(i) => Color::Indexed(i),
        wire::Color::Foreground => palette.text,
        wire::Color::Background => palette.base,
    }
}

fn contrast_ink(palette: Theme, bg: Color) -> Color {
    let light = |color| match color {
        Color::Rgb(r, g, b) => {
            Some((299 * i32::from(r) + 587 * i32::from(g) + 114 * i32::from(b)) / 1000)
        }
        Color::Indexed(i @ 232..=255) => Some(8 + 10 * i32::from(i - 232)),
        _ => None,
    };
    if let (Some(text), Some(base), Some(paper)) =
        (light(palette.text), light(palette.base), light(bg))
        && text.abs_diff(paper) < 90
        && base.abs_diff(paper) > text.abs_diff(paper)
    {
        return palette.base;
    }
    palette.text
}

/// The bytes a program receives for pasted text.
pub fn pasted(text: &str, modes: Modes) -> String {
    let mut text = text.replace("\r\n", "\r").replace('\n', "\r");
    text.retain(|c| !c.is_control() || matches!(c, '\r' | '\t'));
    if modes.bracketed_paste {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

fn encode(event: Event, modes: Modes, program: Option<&str>) -> Option<String> {
    use KeyCode::*;
    if let Event::Paste(text) = event {
        return Some(pasted(&text, modes));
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
        Enter
            if key.modifiers == Mod::SHIFT
                && let Some(input) = wire::shift_enter(&modes, program) =>
        {
            return Some(input.into());
        }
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

    fn original() -> Theme {
        crate::theme::terminal(&crate::settings::Preferences {
            terminal_colors: crate::settings::TerminalColors::Original,
            ..Default::default()
        })
    }

    #[test]
    fn local_graphics_and_web_relays_accept_both_terminal_names() {
        assert!(subline_host("subline-terminal"));
        assert!(subline_host("subline-terminal+kitty"));
        assert!(!subline_host("kitty"));
        assert!(!subline_host("subline-terminal-other"));
    }

    #[test]
    fn terminal_exit_is_distinct_from_losing_the_socket() {
        let (mut socket, mut peer) = Stream::pair().unwrap();
        wire::write(&mut peer, &Notice::Exited(wire::Exit { code: Some(0) })).unwrap();
        drop(peer);
        assert!(matches!(receive(&mut socket), Ok(Notice::Exited(_))));
        assert!(receive(&mut socket).is_err());
    }

    pub(super) fn screen(area: Rect) -> Screen {
        Screen {
            cols: area.width,
            rows: area.height,
            cells: vec![],
            cursor: wire::Cursor {
                col: 0,
                row: 0,
                shape: wire::CursorShape::Block,
                visible: false,
                blinking: false,
            },
            modes: Modes::default(),
            offset: 0,
            history: 0,
            above: 0,
            links: vec![],
            scrolled: 0,
            images: vec![],
        }
    }

    #[test]
    fn the_host_follows_picture_offers_only_while_the_child_is_attached() {
        let folder = tempfile::tempdir().unwrap();
        let mut live = Live::default();
        live.follow_pictures(folder.path(), 17).unwrap();
        assert_eq!(
            wire::paths::picture_child(folder.path()),
            Some(SessionId(17))
        );
        live.disconnect();
        assert_eq!(wire::paths::picture_child(folder.path()), None);
        live.follow_pictures(folder.path(), 42).unwrap();
        assert_eq!(
            wire::paths::picture_child(folder.path()),
            Some(SessionId(42))
        );
    }

    #[test]
    fn an_attached_picture_is_clipped_to_its_pane_and_never_replays_child_text() {
        let area = Rect::new(2, 1, 1, 1);
        let mut s = screen(Rect::new(0, 0, 2, 1));
        s.images.push(wire::ImageRef {
            id: 7,
            version: 1,
            width: 1,
            height: 1,
            cols: 2,
            rows: 1,
        });
        s.cells = vec![
            wire::Cell {
                c: wire::IMAGE_CELL,
                extra: Some("\u{305}\u{305}\x1b]".into()),
                fg: wire::Color::Indexed(7),
                bg: wire::Color::Background,
                flags: 0,
                underline: None,
                link: None
            };
            2
        ];
        let mut live = Live {
            screen: Some(s),
            ..Live::default()
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(5, 3)).unwrap();
        terminal
            .draw(|frame| live.draw(frame, area, false, original()))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(2, 1)].symbol(), "▧");
        let relay = live.relay.insert(wire::relay::Relay::default());
        let s = live.screen.as_ref().unwrap();
        relay.request(s, |_| true);
        let mut output = vec![];
        let notice = Notice::Image {
            id: 7,
            version: 1,
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        };
        assert!(relay.receive(s, &notice, &mut output).unwrap());
        terminal
            .draw(|frame| live.draw(frame, area, false, original()))
            .unwrap();
        let b = terminal.backend().buffer();
        assert_eq!(b[(2, 1)].symbol(), "\u{10eeee}\u{305}\u{305}");
        assert_eq!(b[(3, 1)].symbol(), " ");
        assert!(matches!(b[(2, 1)].fg, Color::Rgb(..)));
    }

    fn linked_label(links: Vec<String>) -> Live {
        let mut s = screen(Rect::new(0, 0, 4, 1));
        s.links = links;
        s.cells = "Open"
            .chars()
            .enumerate()
            .map(|(i, c)| wire::Cell {
                c,
                extra: None,
                fg: wire::Color::Foreground,
                bg: wire::Color::Background,
                flags: 0,
                underline: None,
                link: Some(i as u16),
            })
            .collect();
        Live {
            screen: Some(s),
            web_buttons: true,
            ..Live::default()
        }
    }

    #[test]
    fn web_buttons_keep_their_width_and_never_relay_arbitrary_control_bytes() {
        let area = Rect::new(0, 0, 4, 1);
        let link = "slt-web:abcdefghijklmnopqrstuvwx.html#2/16";
        let mut live = linked_label(vec![
            link.into(),
            format!("{link}\x07"),
            "https://example.org".into(),
        ]);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(4, 1)).unwrap();
        terminal
            .draw(|f| live.draw(f, area, false, original()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer[(0, 0)].symbol(),
            format!("\x1b]8;;{link}\x1b\\O\x1b]8;;\x1b\\")
        );
        for (i, c) in ["p", "e", "n"].into_iter().enumerate() {
            assert_eq!(buffer[(i as u16 + 1, 0)].symbol(), c);
        }
        live.web_buttons = false;
        terminal
            .draw(|f| live.draw(f, area, false, original()))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), "O");
    }

    #[test]
    fn local_image_links_are_only_relayed_on_visible_local_terminal_cells() {
        let area = Rect::new(0, 0, 4, 1);
        let base = if cfg!(windows) { "C:/work" } else { "work" };
        let file = format!("file:///{base}/a%20b.png");
        let local = format!("file://localhost/{base}/b.WeBP");
        let mut live = linked_label(vec![
            file.clone(),
            local.clone(),
            format!("file://other/{base}/a.jpeg"),
            format!("file:///{base}/\x07.gif"),
        ]);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(4, 1)).unwrap();
        terminal
            .draw(|f| live.draw(f, area, false, original()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        for (x, c, link) in [(0, 'O', &file), (1, 'p', &local)] {
            assert_eq!(
                buffer[(x, 0)].symbol(),
                format!("\x1b]8;;{link}\x1b\\{c}\x1b]8;;\x1b\\")
            );
        }
        assert_eq!(buffer[(2, 0)].symbol(), "e");
        assert_eq!(buffer[(3, 0)].symbol(), "n");
        terminal
            .draw(|f| live.draw(f, area, true, original()))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), "O");
        live.web_buttons = false;
        terminal
            .draw(|f| live.draw(f, area, false, original()))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(1, 0)].symbol(), "p");

        let mut saved = ratatui::buffer::Cell::default();
        web_cell(&mut saved, "O", 1, &file);
        assert_eq!(saved.symbol(), " ");
    }

    #[test]
    fn an_address_at_the_edge_of_a_pane_carries_itself_whole() {
        let area = Rect::new(1, 0, 12, 2);
        let mut s = screen(Rect::new(0, 0, 12, 3));
        let cell = |c| wire::Cell {
            c,
            extra: None,
            fg: wire::Color::Foreground,
            bg: wire::Color::Background,
            flags: 0,
            underline: None,
            link: None,
        };
        let set = |s: &mut Screen, rows: [&str; 3], wraps: usize| {
            s.cells = rows.concat().chars().map(cell).collect();
            for row in 0..wraps {
                s.cells[row * 12 + 11].flags = flags::WRAPPED;
            }
        };
        // The last three rows are shown in two, so the top one is out of sight.
        set(&mut s, ["$ echo      ", "see http://a", ".org/b ok   "], 0);
        s.cells[23].flags = flags::WRAPPED;
        s.cursor.row = 2;
        let mut live = Live {
            screen: Some(s.clone()),
            in_slt: true,
            ..Live::default()
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(14, 2)).unwrap();
        let mut draw = |live: &Live| {
            let draw = |f: &mut Frame| live.draw(f, area, false, original());
            terminal.draw(draw).unwrap().buffer.clone()
        };
        let linked = |c: char, to: &str| format!("\x1b]8;;{to}\x1b\\{c}\x1b]8;;\x1b\\");
        assert_eq!(live.top(2), 1);
        let shown = draw(&live);
        for (x, y, c) in [(5, 0, 'h'), (12, 0, 'a'), (1, 1, '.'), (6, 1, 'b')] {
            assert_eq!(shown[(x, y)].symbol(), linked(c, "http://a.org/b"));
        }
        assert_eq!((shown[(1, 0)].symbol(), shown[(8, 1)].symbol()), ("s", "o"));
        // Its end is below the screen: slt opens nothing.
        set(&mut s, ["            ", "see         ", "see http://a"], 3);
        live.screen = Some(s);
        assert_eq!(
            draw(&live)[(5, 1)].symbol(),
            linked('h', wire::links::PATHS_TAKEN)
        );
        live.in_slt = false;
        assert_eq!(draw(&live)[(5, 1)].symbol(), "h");
    }

    #[test]
    fn the_mark_that_takes_paths_keeps_what_its_cell_shows() {
        let mut cell = ratatui::buffer::Cell::default();
        cell.set_symbol("T");
        paths_cell(&mut cell);
        assert_eq!(cell.symbol(), "\x1b]8;;slt-paths:\x1b\\T\x1b]8;;\x1b\\");
    }

    #[test]
    fn terminal_defaults_follow_the_palette_without_recolouring_explicit_cells() {
        let area = Rect::new(0, 0, 6, 2);
        let mut s = screen(Rect::new(0, 0, 5, 1));
        let cell = wire::Cell {
            c: 'X',
            extra: None,
            fg: wire::Color::Foreground,
            bg: wire::Color::Background,
            flags: 0,
            underline: None,
            link: None,
        };
        s.cells = vec![cell; 5];
        s.cells[0].c = '한';
        s.cells[0].flags = flags::WIDE;
        s.cells[1].flags = flags::WIDE_SPACER;
        s.cells[2].fg = wire::Color::Indexed(4);
        s.cells[3].bg = wire::Color::Rgb(56, 55, 53);
        s.cells[4].fg = wire::Color::Rgb(12, 34, 56);
        s.cells[4].bg = wire::Color::Indexed(2);
        s.cells[4].flags = flags::INVERSE;
        let live = Live {
            screen: Some(s),
            ..Live::default()
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(6, 2)).unwrap();
        let paper = Theme {
            text: Color::Rgb(54, 40, 34),
            base: Color::Rgb(255, 251, 240),
            ..original()
        };
        for palette in [original(), paper, original()] {
            for obscured in [true, false] {
                let cells = term
                    .draw(|f| live.draw(f, area, obscured, palette))
                    .unwrap()
                    .buffer;
                for pos in [(0, 0), (1, 0), (5, 0), (1, 1)] {
                    assert_eq!((cells[pos].fg, cells[pos].bg), (palette.text, palette.base));
                }
                assert_eq!(
                    (cells[(2, 0)].fg, cells[(2, 0)].bg),
                    (Color::Indexed(4), palette.base)
                );
                assert_eq!(cells[(3, 0)].bg, Color::Rgb(56, 55, 53));
                assert_eq!(cells[(3, 0)].fg, palette.base);
                assert_eq!(
                    (cells[(4, 0)].fg, cells[(4, 0)].bg),
                    (Color::Rgb(12, 34, 56), Color::Indexed(2))
                );
                assert!(cells[(4, 0)].modifier.contains(Modifier::REVERSED));
            }
        }
    }

    #[test]
    fn shifting_a_wide_glyph_repaints_the_exposed_blank() {
        let area = Rect::new(0, 0, 4, 1);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(4, 1)).unwrap();
        let draw = |start, bg| {
            let mut s = screen(area);
            let blank = wire::Cell {
                c: ' ',
                extra: None,
                fg: wire::Color::Foreground,
                bg: wire::Color::Background,
                flags: 0,
                underline: None,
                link: None,
            };
            s.cells = vec![blank.clone(); 4];
            s.cells[start] = wire::Cell {
                c: '한',
                flags: flags::WIDE,
                bg,
                ..blank.clone()
            };
            s.cells[start + 1] = wire::Cell {
                flags: flags::WIDE_SPACER,
                bg,
                ..blank
            };
            s.cells[3].bg = wire::Color::Indexed(3);
            Live {
                screen: Some(s),
                ..Live::default()
            }
        };
        let first = draw(1, wire::Color::Indexed(4));
        let second = draw(0, wire::Color::Background);
        let before = terminal
            .draw(|f| first.draw(f, area, false, original()))
            .unwrap()
            .buffer
            .clone();
        let after = terminal
            .draw(|f| second.draw(f, area, false, original()))
            .unwrap()
            .buffer;
        let updates = before.diff(after);
        assert!(
            updates
                .iter()
                .any(|(x, _, cell)| *x == 2 && cell.bg == Color::Reset)
        );
        assert!(updates.iter().all(|(x, _, _)| *x != 3));
    }

    #[test]
    fn wheel_accumulates_before_repaint_and_input_returns_to_live_output() {
        let (socket, _peer) = Stream::pair().unwrap();
        let (requests, read) = mpsc::sync_channel(8);
        let (_send, events) = mpsc::sync_channel(1);
        let area = Rect::new(20, 2, 80, 24);
        let mut live = Live {
            link: Some(Link {
                socket,
                size: size(area),
                requests,
                events,
            }),
            screen: Some(Screen {
                history: 5,
                ..screen(area)
            }),
            ..Default::default()
        };
        let wheel = MouseEvent {
            kind: crossterm::event::MouseEventKind::ScrollUp,
            column: area.x,
            row: area.y,
            modifiers: Mod::NONE,
        };
        assert!(!live.mouse(MouseEvent { column: 0, ..wheel }, area).unwrap());
        for _ in 0..3 {
            assert!(live.mouse(wheel, area).unwrap());
        }
        live.input(
            Event::Key(KeyEvent::new(KeyCode::Char(']'), Mod::CONTROL)),
            None,
        )
        .unwrap();
        for expected in [3, 5, 0] {
            assert!(
                matches!(read.try_recv(), Ok(Request::Scroll {offset, above: 0}) if offset == expected)
            );
        }
        assert!(matches!(read.try_recv(), Ok(Request::Input(bytes)) if bytes == [0x1d]));
    }

    #[test]
    fn keys_and_paste_respect_terminal_modes() {
        let modes = Modes {
            app_cursor: true,
            bracketed_paste: true,
            ..Modes::default()
        };
        let key = |code, mods| encode(Event::Key(KeyEvent::new(code, mods)), modes, None).unwrap();
        assert_eq!(key(KeyCode::Up, Mod::NONE), "\x1bOA");
        assert_eq!(key(KeyCode::Left, Mod::CONTROL), "\x1b[1;5D");
        assert_eq!(key(KeyCode::Char('C'), Mod::CONTROL), "\x03");
        assert_eq!(key(KeyCode::Char('w'), Mod::CONTROL), "\x17");
        assert_eq!(key(KeyCode::Char('v'), Mod::CONTROL), "\x16");
        assert_eq!(key(KeyCode::Char(']'), Mod::CONTROL), "\x1d");
        assert_eq!(key(KeyCode::Char('5'), Mod::CONTROL), "\x1d");
        assert_eq!(key(KeyCode::Char('/'), Mod::CONTROL), "\x1f");
        assert_eq!(key(KeyCode::Null, Mod::NONE), "\0");
        assert_eq!(key(KeyCode::Char('가'), Mod::ALT), "\x1b가");
        assert_eq!(key(KeyCode::Enter, Mod::NONE), "\r");
        assert_eq!(key(KeyCode::Enter, Mod::ALT), "\x1b\r");
        assert_eq!(key(KeyCode::Enter, Mod::SHIFT), "\x1b[200~\r\x1b[201~");
        let shift = Event::Key(KeyEvent::new(KeyCode::Enter, Mod::SHIFT));
        let editor = Modes {
            alt_screen: true,
            ..modes
        };
        assert_eq!(encode(shift.clone(), editor, None).unwrap(), "\r");
        assert_eq!(
            encode(shift.clone(), editor, Some("claude")).unwrap(),
            "\x1b[200~\r\x1b[201~"
        );
        assert_eq!(
            encode(shift, Modes { kitty: 7, ..editor }, None).unwrap(),
            "\x1b[13;2u"
        );
        let paste = Event::Paste("a\r\nb\x1b[201~".into());
        assert_eq!(
            encode(paste, modes, None).unwrap(),
            "\x1b[200~a\rb[201~\x1b[201~"
        );
    }
}
