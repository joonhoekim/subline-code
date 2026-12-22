//! Keys, the pointer and what the buttons do.
use super::{
    Action, Editor, LIMIT,
    buffer::{Buffer, Kind, Point},
    compare::Compare,
    search::Search,
};
use crate::{
    keys::{close_editor, editor as keys},
    sessions::clean,
};
use base64::Engine;
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyEventKind, KeyModifiers as Mod, MouseButton, MouseEvent,
    MouseEventKind,
};

impl Editor<'_> {
    /// True when the editor is done.
    pub(super) fn action(&mut self, action: Action) -> bool {
        match action {
            Action::Save => match self.save() {
                Ok(()) => return self.confirm,
                Err(e) => {
                    self.message = clean(&e.to_string());
                    self.confirm = false;
                }
            },
            Action::Close => {
                if !self.is_dirty() {
                    return true;
                }
                self.confirm = true;
            }
            Action::Cancel => self.confirm = false,
            Action::Discard => return true,
            Action::Wrap => {
                self.view.wrap = !self.view.wrap;
                self.view.top.1 = 0;
                self.away = false;
            }
            Action::Find => self.open_search(),
            Action::CloseSearch => self.search = None,
            Action::Field(replacing) => {
                if let Some(search) = &mut self.search {
                    (search.typing, search.replacing) = (true, replacing);
                }
            }
            Action::Case => {
                if let Some(search) = &mut self.search {
                    search.case = !search.case;
                }
                self.look();
            }
            Action::Step(delta) => {
                if let Some(search) = &mut self.search {
                    self.buffer.settle();
                    search.step(&mut self.buffer, delta);
                    search.from = self.buffer.cursor;
                    self.away = false;
                }
            }
            Action::Replace => {
                if let Some(search) = &mut self.search {
                    search.replace(&mut self.buffer);
                    self.away = false;
                }
            }
            Action::ReplaceAll => {
                if let Some(search) = &mut self.search {
                    let count = search.replace_all(&mut self.buffer, LIMIT as usize);
                    self.message = match count {
                        None => "The text would exceed 512 KiB".into(),
                        Some(0) => "Nothing to replace".into(),
                        Some(count) => format!("Replaced {count} · Ctrl+Z takes it back"),
                    };
                    self.away = false;
                }
            }
            Action::Compare => self.compare(),
            Action::Merge => self.merge(),
            Action::Theirs => self.take_theirs(),
            Action::Mine => self.keep_mine(),
        }
        false
    }

    /// Show what differs from the file, or go back to the text.
    fn compare(&mut self) {
        if self.compare.take().is_some() {
            return;
        }
        let disk = self.conflict.as_ref().unwrap_or(&self.seen);
        let text = disk.as_deref().unwrap_or_default();
        let lines: Vec<_> = text.lines().map(str::to_owned).collect();
        let mut mine = self.buffer.lines().to_vec();
        // The last line is empty when the text ends with a line break.
        if mine.last().is_some_and(String::is_empty) {
            mine.pop();
        }
        let compare = Compare::new(&lines, &mine);
        if compare.is_empty() {
            self.message = "Nothing differs from the file".into();
        } else {
            self.compare = Some(compare);
        }
    }

    fn open_search(&mut self) {
        let seed = self.buffer.selection().filter(|(a, b)| a.0 == b.0);
        let search = self.search.get_or_insert_with(Search::default);
        search.typing = true;
        search.replacing = false;
        search.from = self.buffer.cursor;
        if let Some((from, to)) = seed {
            search.find = self.buffer.text(from, to).as_str().into();
            search.from = from;
        }
        self.look();
    }

    /// Search again after the query changed, and show the match.
    fn look(&mut self) {
        if let Some(search) = &mut self.search {
            search.refresh(&self.buffer);
            search.show(&mut self.buffer);
            self.away = false;
        }
    }

    fn insert(&mut self, text: &str, kind: Kind) {
        let size: usize = self.buffer.lines().iter().map(|l| l.len() + 1).sum();
        if size + text.len() > LIMIT as usize {
            self.message = "The built-in editor holds up to 512 KiB".into();
            return;
        }
        let at = self.buffer.cursor;
        let (from, to) = self.buffer.selection().unwrap_or((at, at));
        self.buffer.replace(from, to, text, kind);
    }

    /// Remove the selection, or what is between the cursor and a place.
    fn erase(&mut self, to: impl Fn(&Buffer) -> Point) {
        let at = self.buffer.cursor;
        let selection = self.buffer.selection();
        let kind = if selection.is_some() {
            Kind::Other
        } else {
            Kind::Erasing
        };
        let (from, to) = selection.unwrap_or_else(|| {
            let to = to(&self.buffer);
            (at.min(to), at.max(to))
        });
        if from != to {
            self.buffer.replace(from, to, "", kind);
        }
    }

    /// Copy the selection, or the whole line. The terminal passes it on to the
    /// clipboard of the system, also over a remote connection.
    fn copy(&mut self) -> (Point, Point) {
        let line = self.buffer.cursor.0;
        let (from, to) = self.buffer.selection().unwrap_or_else(|| {
            let next = (line + 1, 0);
            let end = if next.0 < self.buffer.lines().len() {
                next
            } else {
                self.buffer.end()
            };
            ((line, 0), end)
        });
        self.clip = self.buffer.text(from, to);
        let text = base64::engine::general_purpose::STANDARD.encode(&self.clip);
        self.copied = format!("\x1b]52;c;{text}\x07").into_bytes();
        (from, to)
    }

    /// Move the first or the last lines of the selection by one indent.
    fn indent(&mut self, back: bool) {
        let tabs = self.buffer.lines().iter().any(|l| l.starts_with('\t'));
        let unit = if tabs { "\t" } else { "    " };
        let selection = self.buffer.selection();
        let (from, to) = selection.unwrap_or((self.buffer.cursor, self.buffer.cursor));
        if !back && from.0 == to.0 {
            let column = self.view.column(&self.buffer);
            let text = if tabs { unit } else { &unit[column % 4..] };
            return self.insert(text, Kind::Typing);
        }
        // A selection that ends before a line does not include that line.
        let last = to.0 - usize::from(to.1 == 0 && to.0 > from.0);
        let part = |line: usize| {
            let text = &self.buffer.lines()[line];
            if !back {
                return (!text.is_empty()).then(|| ((line, 0), (line, 0), unit.to_owned()));
            }
            let spaces = text.bytes().take(4).take_while(|&b| b == b' ').count();
            let size = if text.starts_with('\t') { 1 } else { spaces };
            (size > 0).then(|| ((line, 0), (line, size), String::new()))
        };
        let parts: Vec<_> = (from.0..=last).filter_map(part).collect();
        if parts.is_empty() {
            return;
        }
        let cursor = self.buffer.cursor;
        let grown = |line: usize, size: usize| {
            let old = parts.iter().find(|p| p.0.0 == line);
            old.map_or(size, |(_, to, new)| (size + new.len()).saturating_sub(to.1))
        };
        let (cursor_after, many) = ((cursor.0, grown(cursor.0, cursor.1)), selection.is_some());
        self.buffer.replace_all(parts, Kind::Other);
        if many {
            self.buffer.anchor = Some((from.0, 0));
            self.buffer.cursor = (last, self.buffer.lines()[last].len());
        } else {
            self.buffer.cursor = self.buffer.clamp(cursor_after);
        }
    }

    fn text_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(Mod::CONTROL);
        let alt = k.modifiers.contains(Mod::ALT);
        let shift = k.modifiers.contains(Mod::SHIFT);
        self.message.clear();
        self.away = false;
        let buffer = &self.buffer;
        let at = buffer.cursor;
        let page = self.view.height().saturating_sub(1).max(1) as i32;
        let goal = self.goal.take();
        let mut rows = None;
        let moved = match k.code {
            Key::Left if ctrl || alt => Some(buffer.word(at, false)),
            Key::Right if ctrl || alt => Some(buffer.word(at, true)),
            // Without Shift a selection ends at its edge.
            Key::Left | Key::Right if !shift && buffer.selection().is_some() => {
                let (from, to) = buffer.selection().unwrap();
                Some(if k.code == Key::Left { from } else { to })
            }
            Key::Left => Some(buffer.step(at, false)),
            Key::Right => Some(buffer.step(at, true)),
            Key::Home if ctrl => Some((0, 0)),
            Key::End if ctrl => Some(buffer.end()),
            Key::Home => Some(self.view.edge(buffer, false)),
            Key::End => Some(self.view.edge(buffer, true)),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                rows = match k.code {
                    Key::Up => Some(-1),
                    Key::Down => Some(1),
                    Key::PageUp => Some(-page),
                    _ => Some(page),
                };
                let column = goal.unwrap_or_else(|| self.view.column(buffer));
                self.goal = Some(column);
                rows.map(|by| self.view.vertical(buffer, by, column))
            }
            _ => None,
        };
        if let Some(to) = moved {
            self.buffer.settle();
            if rows.is_none() {
                self.goal = None;
            }
            self.buffer.anchor = shift.then(|| self.buffer.anchor.unwrap_or(at));
            self.buffer.cursor = to;
            return;
        }
        match k.code {
            Key::Backspace if ctrl || alt => self.erase(|b| b.word(b.cursor, false)),
            Key::Char('w') if ctrl => self.erase(|b| b.word(b.cursor, false)),
            Key::Delete if ctrl || alt => self.erase(|b| b.word(b.cursor, true)),
            Key::Backspace => self.erase(|b| b.step(b.cursor, false)),
            // Older terminals send this for Backspace.
            Key::Char('h') if ctrl => self.erase(|b| b.step(b.cursor, false)),
            Key::Delete => self.erase(|b| b.step(b.cursor, true)),
            Key::Char('k') if ctrl => self.erase(|b| (b.cursor.0, b.lines()[b.cursor.0].len())),
            Key::Char('z' | 'Z') if ctrl && shift => self.redo(),
            Key::Char('z') if ctrl => {
                if !self.buffer.undo() {
                    self.message = "Nothing to undo".into();
                }
            }
            Key::Char('y') if ctrl => self.redo(),
            Key::Char('a') if ctrl => {
                self.buffer.anchor = Some((0, 0));
                self.buffer.cursor = self.buffer.end();
                // The text on screen stays where it is.
                self.away = true;
            }
            Key::Char('c') if ctrl => {
                self.copy();
                self.message = "Copied".into();
            }
            Key::Char('x') if ctrl => {
                let (from, to) = self.copy();
                self.buffer.replace(from, to, "", Kind::Other);
            }
            Key::Char('v') if ctrl => {
                if self.clip.is_empty() {
                    self.message = "Paste with your terminal's own key".into();
                } else {
                    let text = self.clip.clone();
                    self.insert(&text, Kind::Other);
                }
            }
            Key::Tab => self.indent(shift),
            Key::BackTab => self.indent(true),
            Key::Enter => {
                let at = self.buffer.selection().map_or(at, |(from, _)| from);
                let line = &self.buffer.lines()[at.0][..at.1];
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                let text = format!("\n{}", &line[..indent]);
                self.insert(&text, Kind::Other);
            }
            Key::Char(c) if !ctrl && !alt && !c.is_control() => {
                self.insert(c.encode_utf8(&mut [0; 4]), Kind::Typing);
            }
            _ => {}
        }
    }

    fn redo(&mut self) {
        if !self.buffer.redo() {
            self.message = "Nothing to redo".into();
        }
    }

    /// Keys while the bar has the keyboard.
    fn search_key(&mut self, k: KeyEvent) -> bool {
        let Some(search) = self.search.as_mut().filter(|s| s.typing) else {
            return false;
        };
        let (shift, alt) = (
            k.modifiers.contains(Mod::SHIFT),
            k.modifiers.contains(Mod::ALT),
        );
        self.message.clear();
        let action = match k.code {
            Key::Enter if alt => Action::ReplaceAll,
            Key::Enter if search.replacing && !shift => Action::Replace,
            Key::Enter | Key::Up if shift || k.code == Key::Up => Action::Step(-1),
            Key::Enter | Key::Down => Action::Step(1),
            Key::Tab | Key::BackTab => Action::Field(!search.replacing),
            _ if keys::CASE.pressed(&k) => Action::Case,
            _ => {
                let field = if search.replacing {
                    &mut search.with
                } else {
                    &mut search.find
                };
                let old = field.to_string();
                if field.key(&k).is_ok() && *field != *old && !search.replacing {
                    self.look();
                }
                return true;
            }
        };
        self.action(action);
        true
    }

    fn mouse(&mut self, m: MouseEvent) -> bool {
        let point = (m.column, m.row).into();
        let inside = self.view.area().contains(point);
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta = if m.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                };
                if let Some(compare) = &mut self.compare {
                    compare.scroll(delta);
                } else if inside && m.modifiers.contains(Mod::SHIFT) && !self.view.wrap {
                    self.view.left = self.view.left.saturating_add_signed(delta as isize * 2);
                    self.away = true;
                } else if inside {
                    self.view.scroll(&self.buffer, delta);
                    self.away = true;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let button = self.buttons.iter().rev().find(|(r, _)| r.contains(point));
                if let Some((_, action)) = button {
                    return self.action(*action);
                }
                if self.confirm || self.compare.is_some() || !inside {
                    return false;
                }
                if let Some(search) = &mut self.search {
                    search.typing = false;
                }
                let shift = m.modifiers.contains(Mod::SHIFT);
                let old = self.buffer.anchor.unwrap_or(self.buffer.cursor);
                let to = self.view.place(&self.buffer, point);
                self.buffer.settle();
                self.buffer.cursor = to;
                self.buffer.anchor = Some(if shift { old } else { to });
                self.goal = None;
                // The clicked line stays below the pointer.
                self.away = true;
            }
            MouseEventKind::Drag(MouseButton::Left)
                if !self.confirm && self.compare.is_none() && self.buffer.anchor.is_some() =>
            {
                let area = self.view.area();
                if m.row < area.y {
                    self.view.scroll(&self.buffer, -1);
                } else if m.row >= area.bottom() {
                    self.view.scroll(&self.buffer, 1);
                }
                self.buffer.cursor = self.view.place(&self.buffer, point);
                self.away = true;
            }
            _ => {}
        }
        false
    }

    pub(super) fn handle(&mut self, input: Event) -> bool {
        let k = match input {
            Event::Mouse(m) => return self.mouse(m),
            Event::Paste(text) => {
                self.paste(&text);
                return false;
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            _ => return false,
        };
        let conflict = self.conflict.is_some() && !self.confirm;
        let action = match k.code {
            Key::Esc if self.confirm => Action::Cancel,
            Key::Esc if self.compare.is_some() => Action::Compare,
            Key::Esc if self.search.is_some() => Action::CloseSearch,
            Key::Esc => Action::Close,
            _ if keys::SAVE.pressed(&k) => Action::Save,
            _ if self.confirm && close_editor::SAVE.pressed(&k) => Action::Save,
            _ if self.confirm && close_editor::DISCARD.pressed(&k) => Action::Discard,
            _ if self.confirm => return false,
            _ if keys::COMPARE.pressed(&k) => Action::Compare,
            _ if conflict && self.seen.is_some() && keys::MERGE.pressed(&k) => Action::Merge,
            _ if conflict && keys::THEIRS.pressed(&k) => Action::Theirs,
            _ if conflict && keys::MINE.pressed(&k) => Action::Mine,
            _ if self.compare.is_some() => {
                let compare = self.compare.as_mut().unwrap();
                compare.scroll(match k.code {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -compare.page(),
                    Key::PageDown => compare.page(),
                    Key::Home => i32::MIN,
                    Key::End => i32::MAX,
                    _ => 0,
                });
                return false;
            }
            _ if keys::WRAP.pressed(&k) => Action::Wrap,
            _ if keys::FIND.pressed(&k) => Action::Find,
            _ if self.search.is_some() && keys::NEXT.pressed(&k) => Action::Step(1),
            _ if self.search.is_some() && keys::PREVIOUS.pressed(&k) => Action::Step(-1),
            _ => {
                if !self.search_key(k) {
                    self.text_key(k);
                }
                return false;
            }
        };
        self.message.clear();
        self.action(action)
    }

    fn paste(&mut self, text: &str) {
        if self.confirm || self.compare.is_some() {
            return;
        }
        self.message.clear();
        self.away = false;
        if let Some(search) = self.search.as_mut().filter(|s| s.typing) {
            let line = text.lines().find(|l| !l.is_empty()).unwrap_or_default();
            if search.replacing {
                search.with.insert_clipped(line, 1024);
            } else {
                search.find.insert_clipped(line, 1024);
                self.look();
            }
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let control = |c: char| c.is_control() && !matches!(c, '\t' | '\n');
        if text.contains(control) {
            self.message = "Paste contains control characters".into();
        } else {
            self.insert(&text, Kind::Other);
        }
    }

    /// What the watching thread would report now.
    #[cfg(test)]
    pub(super) fn look_at_disk(&mut self) {
        let content = super::disk::content(self.path).unwrap();
        self.on_disk(content);
    }
}
