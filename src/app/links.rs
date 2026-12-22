//! Ctrl+click in the focused terminal. A file named on the screen opens in the
//! pane beside it, at its line. The rules for what is a link belong to
//! `subline_terminal_proto::links`, so they are the terminal window's own.
use super::*;

use crate::{
    files::{self, Column, Place, link},
    workspace::Split,
};
use crossterm::event::MouseEvent;
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Modifier,
};
use std::{
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};
use subline_terminal_proto::{
    Screen,
    links::{self, Ground},
};

/// A disk that does not answer must not swallow the click.
const PATIENCE: Duration = Duration::from_millis(700);
/// Threads that may wait for such a disk. Links rest until one returns.
const LOOKS: usize = 4;
/// A pane that is narrower keeps its width, and the file takes its place.
const SPLIT: u16 = 72;

type Cell = (usize, usize);

#[derive(Debug, Clone, PartialEq)]
enum Destination {
    Web(String),
    File(PathBuf, Option<Place>),
}

#[derive(Default)]
struct Found {
    destination: Option<Destination>,
    cells: Vec<Cell>,
}

struct Look {
    session: u64,
    at: Cell,
    answer: Receiver<Found>,
    until: Instant,
}

/// What a press waits for, with the events that belong to the program if there
/// is no link under it.
struct Press {
    look: Look,
    events: Vec<MouseEvent>,
}

#[derive(Default)]
pub struct Links {
    press: Option<Press>,
    /// The rest of a click that opened a link is not the program's.
    taken: bool,
    hover: Option<Look>,
    /// The cell last looked at while Ctrl was held, and its link.
    over: Option<(u64, Cell)>,
    pub cells: Vec<Cell>,
    /// Each thread that looks holds a copy.
    looks: Arc<()>,
}

impl Links {
    pub fn waiting(&self) -> bool {
        // An answer that is overdue is no reason to keep the window busy.
        let due = |look: &Look| Instant::now() < look.until;
        self.press.is_some() || self.hover.as_ref().is_some_and(due)
    }

    /// Text under the pointer has changed.
    pub fn forget(&mut self) {
        self.hover = None;
        self.over = None;
        self.cells.clear();
    }

    /// Underline the link under the pointer on what `Live` drew.
    pub fn draw(&self, f: &mut Frame, area: Rect, top: usize) {
        for &(row, col) in &self.cells {
            let Some(row) = row.checked_sub(top) else {
                continue;
            };
            if row < area.height as usize && col < area.width as usize {
                let at = (area.x + col as u16, area.y + row as u16);
                if let Some(cell) = f.buffer_mut().cell_mut(at) {
                    cell.modifier.insert(Modifier::UNDERLINED);
                }
            }
        }
    }
}

/// Runs on a thread, because a disk can be slow.
fn find(screen: &Screen, at: Cell, ground: &Ground, local: bool) -> Option<Found> {
    let found = links::at(screen, at, ground, &|path| path.is_file())?;
    let target = found.target;
    let scheme = target.split_once("://").map(|(scheme, _)| scheme);
    let destination = match scheme.map(str::to_ascii_lowercase).as_deref() {
        Some("http" | "https") => Destination::Web(target),
        // Tools mark file names with the name of the machine in front.
        Some("file") if local => {
            let (path, part) = link::file_url(&target)?;
            let line = part.as_deref().and_then(link::line);
            let place = line.map(|line| Place {
                line,
                column: Column::Whole,
            });
            Destination::File(path.canonicalize().ok().filter(|p| p.is_file())?, place)
        }
        None if Path::new(&target).is_absolute() => {
            let place = found.place.map(incoming::place);
            Destination::File(Path::new(&target).canonicalize().ok()?, place)
        }
        _ => return None,
    };
    Some(Found {
        destination: Some(destination),
        cells: found.cells,
    })
}

impl App {
    /// True when a mouse event of the focused terminal is a link's.
    pub fn link_pointer(&mut self, m: MouseEvent) -> Result<bool, String> {
        let left = MouseButton::Left;
        let control = m.modifiers.contains(KeyModifiers::CONTROL);
        if m.kind == MouseEventKind::Down(left) {
            self.release_press()?;
            self.links.taken = false;
            if !control {
                return Ok(false);
            }
            let Some(look) = self.link_under(m) else {
                return Ok(false);
            };
            self.links.press = Some(Press {
                look,
                events: vec![m],
            });
            return Ok(true);
        }
        let rest = matches!(m.kind, MouseEventKind::Up(b) | MouseEventKind::Drag(b) if b == left);
        if rest {
            if let Some(press) = &mut self.links.press {
                // A long drag has only one end that matters.
                if press.events.len() > 2 {
                    press.events.pop();
                }
                press.events.push(m);
                return Ok(true);
            }
            return Ok(self.links.taken);
        }
        if m.kind == MouseEventKind::Moved {
            self.hover_link(m, control);
        }
        Ok(false)
    }

    fn hover_link(&mut self, m: MouseEvent, control: bool) {
        let at = self.terminal().zip(self.terminal_cell(m));
        if !control || at.is_none() {
            self.links.forget();
        } else if at != self.links.over {
            if at.is_some_and(|(_, cell)| self.links.cells.contains(&cell)) {
                self.links.over = at;
                return;
            }
            // One thread at a time. The next movement asks again.
            if self.links.hover.is_none() {
                self.links.cells.clear();
                self.links.hover = self.link_under(m);
                self.links.over = at;
            }
        }
    }

    fn terminal_cell(&self, m: MouseEvent) -> Option<Cell> {
        let at = Position::new(m.column, m.row);
        self.live.cell(self.layout.body, at)
    }

    /// Look for a link under the pointer on a thread.
    fn link_under(&self, m: MouseEvent) -> Option<Look> {
        if Arc::strong_count(&self.links.looks) > LOOKS {
            return None;
        }
        let session = self.terminal()?;
        let at = self.terminal_cell(m)?;
        let screen = self.live.screen()?.clone();
        let row = self.reports.iter().find(|s| s.id == session);
        // Text from another machine names files of that machine.
        let local = !row.is_some_and(|s| s.away);
        let mut bases = vec![];
        if local {
            let dir = row.and_then(|s| s.dir.clone());
            let root = dir.as_deref().and_then(|dir| self.index_at(dir));
            bases.extend(dir);
            bases.push(self.roots[root.unwrap_or(self.selected)].clone());
        }
        let ground = Ground {
            home: std::env::var_os("HOME").map(PathBuf::from),
            bases,
            spaced: true,
            ..Ground::default()
        };
        let (send, answer) = mpsc::sync_channel(1);
        let looks = self.links.looks.clone();
        thread::spawn(move || {
            let _looks = looks;
            let _ = send.send(find(&screen, at, &ground, local).unwrap_or_default());
        });
        Some(Look {
            session,
            at,
            answer,
            until: Instant::now() + PATIENCE,
        })
    }

    /// Give a held press to the program after all.
    pub fn release_press(&mut self) -> Result<(), String> {
        let Some(press) = self.links.press.take() else {
            return Ok(());
        };
        if !self.attached || self.terminal() != Some(press.look.session) {
            return Ok(());
        }
        for event in press.events {
            self.live.mouse(event, self.layout.body)?;
        }
        Ok(())
    }

    /// Apply what the threads found. True redraws the window.
    pub fn poll_links(&mut self) -> bool {
        if !self.attached {
            // The release that follows has nowhere to go either.
            self.links.press = None;
            self.links.taken = false;
            let shown = !self.links.cells.is_empty();
            self.links.forget();
            return shown;
        }
        let mut changed = false;
        if let Some(look) = &self.links.hover {
            match look.answer.try_recv() {
                Ok(found) => {
                    let current = self.links.over == Some((look.session, look.at));
                    self.links.hover = None;
                    if current {
                        self.links.cells = found.cells;
                        changed = true;
                    } else {
                        // The pointer went on meanwhile.
                        self.links.over = None;
                    }
                }
                Err(TryRecvError::Disconnected) => self.links.hover = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(press) = &self.links.press else {
            return changed;
        };
        let found = match press.look.answer.try_recv() {
            Err(TryRecvError::Empty) if Instant::now() < press.look.until => return changed,
            found => found.ok().and_then(|found| found.destination),
        };
        let result = match found {
            Some(destination) if self.terminal() == Some(press.look.session) => {
                let ended = |e: &MouseEvent| matches!(e.kind, MouseEventKind::Up(_));
                self.links.taken = !press.events.iter().any(ended);
                self.links.press = None;
                self.open_destination(destination)
            }
            _ => self.release_press(),
        };
        if let Err(e) = result {
            self.error = Some(e);
        }
        true
    }

    fn open_destination(&mut self, destination: Destination) -> Result<(), String> {
        self.error = None;
        let (path, place) = match destination {
            Destination::Web(url) => return self.browse(&url),
            Destination::File(path, place) => (path, place),
        };
        let index = self.index_at(&path).ok_or_else(|| {
            let path = clean(&path.to_string_lossy());
            format!("{path} is in no project of this window")
        })?;
        if index != self.selected {
            let root = self.roots[index].clone();
            return self.go_to(&root, incoming::Item::Page(Page::File(path), place));
        }
        self.remember();
        let view = files::first_view(&self.preferences, &path);
        let split = match self.layout.geometry.panes[..] {
            [pane] if pane.area.width >= SPLIT => Split::Allowed,
            [_] => Split::Hidden,
            _ => Split::Shown,
        };
        let page = Page::File(path.clone());
        if self.current_mut().beside(page, view, place, split) {
            self.prepare_panes();
            return Ok(());
        }
        self.open_file(&path, place)
    }
}

#[cfg(test)]
mod tests;
