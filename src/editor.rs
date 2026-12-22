//! File editing owns the terminal until the user returns to the workbench.
mod buffer;
mod colour;
mod compare;
mod disk;
mod draw;
mod input;
mod merge;
mod search;
mod view;

use crate::{files::follow, sessions::clean};
use buffer::{Buffer, Kind};
use colour::Colour;
use compare::Compare;
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use disk::{Content, LIMIT, Saved, Watch};
use ratatui::{DefaultTerminal, layout::Rect};
use search::Search;
use std::{
    env,
    fs::Permissions,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use view::View;

pub struct Request {
    pub path: PathBuf,
    pub root: PathBuf,
    pub top: usize,
    pub wrap: bool,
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
    editor.view.wrap = request.wrap;
    let mut stale = true;
    loop {
        stale |= editor.poll();
        if stale {
            terminal.draw(|f| editor.draw(f))?;
            stale = false;
        }
        let wait = if editor.colour.waiting() { 15 } else { 250 };
        if !event::poll(Duration::from_millis(wait))? {
            continue;
        }
        let input = event::read()?;
        if matches!(input, Event::Mouse(m) if m.kind == MouseEventKind::Moved) {
            continue;
        }
        if editor.handle(input) {
            return Ok(());
        }
        stale = true;
        // The terminal takes copied text from the same stream as the screen.
        let copied = std::mem::take(&mut editor.copied);
        if !copied.is_empty() {
            let mut out = io::stdout();
            out.write_all(&copied)?;
            out.flush()?;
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Save,
    Close,
    Cancel,
    Discard,
    Wrap,
    Find,
    Case,
    Step(isize),
    Replace,
    ReplaceAll,
    /// The keyboard goes to the first or the second field of the search.
    Field(bool),
    CloseSearch,
    Compare,
    Merge,
    Theirs,
    Mine,
}

/// The lines of a text that this editor can show and write back unchanged.
fn parse(text: &str) -> io::Result<(&'static str, Vec<String>)> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<_> = text.split(newline).map(str::to_owned).collect();
    let unusual = |line: &String| {
        line.len() > u16::MAX.into() || line.chars().any(|c| c.is_control() && c != '\t')
    };
    if lines.iter().any(unusual) {
        return Err(io::Error::other(
            "Use an external editor for binary data, mixed line endings or very long lines",
        ));
    }
    Ok((newline, lines))
}

struct Editor<'a> {
    path: &'a Path,
    /// The file as it was read or saved last.
    seen: Content,
    /// What another program made of it since, while there are edits here.
    conflict: Option<Content>,
    permissions: Permissions,
    newline: &'static str,
    buffer: Buffer,
    /// Whether the text differs from the file, and for which version.
    dirty: (u64, bool),
    view: View,
    /// The wheel moved the text away from the cursor.
    away: bool,
    /// The column that moving up and down returns to.
    goal: Option<usize>,
    colour: Colour,
    watch: Watch,
    search: Option<Search>,
    compare: Option<Compare>,
    confirm: bool,
    message: String,
    /// What was copied here last, and what the terminal still has to hear.
    clip: String,
    copied: Vec<u8>,
    buttons: Vec<(Rect, Action)>,
}

impl<'a> Editor<'a> {
    fn open(path: &'a Path, top: usize) -> io::Result<Self> {
        let (text, meta) = disk::read(path)?;
        let (newline, lines) = parse(&text)?;
        let mut buffer = Buffer::new(lines);
        buffer.cursor = buffer.clamp((top, 0));
        let view = View::at(buffer.cursor.0);
        Ok(Self {
            path,
            seen: Some(text),
            conflict: None,
            permissions: meta.permissions(),
            newline,
            dirty: (buffer.version(), false),
            buffer,
            view,
            away: false,
            goal: None,
            colour: Colour::start(path),
            watch: Watch::of(path),
            search: None,
            compare: None,
            confirm: false,
            message: String::new(),
            clip: String::new(),
            copied: vec![],
            buttons: vec![],
        })
    }

    fn text(&self) -> String {
        self.buffer.lines().join(self.newline)
    }

    fn is_dirty(&mut self) -> bool {
        let version = self.buffer.version();
        if self.dirty.0 != version {
            self.dirty = (version, self.seen.as_ref() != Some(&self.text()));
        }
        self.dirty.1
    }

    /// The file on disk is `seen` now.
    fn settle(&mut self, seen: Content) {
        self.dirty = (self.buffer.version(), seen.as_ref() != Some(&self.text()));
        self.seen = seen;
        self.conflict = None;
        self.compare = None;
    }

    /// Take in what happened in the background. True when the screen changed.
    fn poll(&mut self) -> bool {
        let splices = self.buffer.take_splices();
        self.colour.follow(splices, self.buffer.lines());
        let version = self.buffer.version();
        let mut changed = self.colour.poll(version, self.buffer.lines());
        match self.watch.news() {
            None => {}
            Some(Ok(content)) => changed |= self.on_disk(content),
            Some(Err(error)) => {
                self.message = clean(&error);
                changed = true;
            }
        }
        changed
    }

    /// Another look at the file found this.
    fn on_disk(&mut self, content: Content) -> bool {
        if content == self.seen {
            // The other program took its change back.
            let had = self.conflict.take().is_some();
            self.compare = self.compare.take().filter(|_| !had);
            return had;
        }
        if self.conflict.as_ref() == Some(&content) {
            return false;
        }
        if content.as_ref() == Some(&self.text()) {
            self.settle(content);
            return true;
        }
        if !self.is_dirty()
            && let Some(text) = &content
        {
            match parse(text) {
                Ok((newline, lines)) => {
                    self.newline = newline;
                    self.set_lines(&lines);
                    self.settle(content);
                    self.message = "The file changed on disk and was read again".into();
                }
                Err(error) => self.message = error.to_string(),
            }
            return true;
        }
        self.compare = None;
        self.conflict = Some(content);
        true
    }

    /// Replace the text as one step that changes only the lines that differ.
    /// The cursor stays on its line.
    fn set_lines(&mut self, new: &[String]) {
        let old = self.buffer.lines();
        let count = old.len();
        let end = |line: usize| (line, old[line].len());
        let (line, byte) = self.buffer.cursor;
        let cursor = (follow(old, new, line), byte);
        let parts = merge::diff(old, new).into_iter().map(|h| {
            let text = new[h.new.clone()].join("\n");
            let (a, b) = (h.old.start, h.old.end);
            if a < b && !h.new.is_empty() {
                ((a, 0), end(b - 1), text)
            } else if a < b && b < count {
                ((a, 0), (b, 0), text)
            } else if a < b {
                (a.checked_sub(1).map_or((0, 0), end), end(b - 1), text)
            } else if a < count {
                ((a, 0), (a, 0), text + "\n")
            } else {
                (end(count - 1), end(count - 1), format!("\n{text}"))
            }
        });
        let parts = parts.collect();
        self.buffer.replace_all(parts, Kind::Other);
        self.buffer.cursor = self.buffer.clamp(cursor);
    }

    /// The text that the other program wrote, if this editor can hold it.
    fn theirs(&mut self) -> Option<(&'static str, Vec<String>)> {
        let text = self.conflict.as_ref()?.as_ref()?;
        match parse(text) {
            Ok(found) => Some(found),
            Err(error) => {
                self.message = error.to_string();
                None
            }
        }
    }

    fn take_theirs(&mut self) {
        let Some((newline, lines)) = self.theirs() else {
            return;
        };
        self.newline = newline;
        self.set_lines(&lines);
        let seen = self.conflict.take().flatten();
        self.settle(seen);
        self.message = "Read from disk. Ctrl+Z brings your text back".into();
    }

    fn keep_mine(&mut self) {
        if let Some(seen) = self.conflict.take() {
            self.settle(seen);
            self.message = "Your text stays. Save writes it to the file".into();
        }
    }

    fn merge(&mut self) {
        let Some((newline, theirs)) = self.theirs() else {
            return;
        };
        let base = self.seen.as_deref().map(parse);
        let Some(Ok((_, base))) = base else {
            self.message = "A line is too long to merge. Compare, then take or keep".into();
            return;
        };
        let merged = merge::merge(&base, self.buffer.lines(), &theirs);
        self.newline = newline;
        self.set_lines(&merged.lines);
        let seen = self.conflict.take().flatten();
        self.settle(seen);
        self.message = match merged.overlaps.len() {
            0 => "Merged. Save writes the result".into(),
            count => {
                self.buffer.cursor = self.buffer.clamp((merged.overlaps[0].start, 0));
                let places = if count == 1 { "place" } else { "places" };
                format!(
                    "Merged. {count} {places} changed twice and kept your text · {} shows",
                    crate::keys::editor::COMPARE.key()
                )
            }
        };
    }

    fn save(&mut self) -> io::Result<()> {
        let text = self.text();
        if self.seen.as_ref() != Some(&text) {
            match disk::save(self.path, &self.seen, &self.permissions, &text)? {
                Saved::Done => self.settle(Some(text)),
                Saved::Changed(content) => {
                    self.on_disk(content);
                    if self.is_dirty() {
                        return Err(io::Error::other(
                            "File changed on disk. Your edits are still open.",
                        ));
                    }
                }
            }
        }
        self.message = "Saved".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
