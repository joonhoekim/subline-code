//! Parts of a record file, always whole lines. A file can have hundreds of
//! megabytes, grow meanwhile and end in half a line.
use super::{Decoded, Event, Format, TEXT_LIMIT};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// How much one step reads. A longer line takes more.
pub const STEP: u64 = 512 * 1024;
/// A longer line is skipped and counted. It is most likely a picture.
const LINE_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id(pub u64, pub u64);

/// One line that has something to show or that could not be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: u64,
    /// None for a record of an unknown kind.
    pub events: Option<Vec<Event>>,
}

pub struct Record {
    file: File,
    pub id: Id,
    pub len: u64,
}

/// Whole lines from `start` to `end`. No bytes when one line is too long.
struct Part {
    start: u64,
    end: u64,
    bytes: Vec<u8>,
}

impl Record {
    pub fn open(path: &Path) -> io::Result<Self> {
        // Another kind of file could block or never end.
        let file = File::options()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("Not a file"));
        }
        Ok(Self {
            file,
            id: Id(meta.dev(), meta.ino()),
            len: meta.len(),
        })
    }

    fn bytes(&mut self, from: u64, to: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity((to - from) as usize);
        self.file.seek(SeekFrom::Start(from))?;
        (&mut self.file).take(to - from).read_to_end(&mut bytes)?;
        if (bytes.len() as u64) < to - from {
            return Err(io::Error::other("The record became shorter"));
        }
        Ok(bytes)
    }

    /// The start of the line that has the byte before `end`.
    fn line_start(&mut self, end: u64) -> io::Result<u64> {
        let mut to = end;
        while to > 0 {
            let from = to.saturating_sub(STEP);
            let bytes = self.bytes(from, to)?;
            if let Some(i) = bytes.iter().rposition(|&b| b == b'\n') {
                return Ok(from + i as u64 + 1);
            }
            to = from;
        }
        Ok(0)
    }

    /// The last bytes, at most `most` of them.
    pub fn tail(&mut self, most: u64) -> io::Result<Vec<u8>> {
        self.bytes(self.len.saturating_sub(most), self.len)
    }

    /// The end of the last complete line.
    pub fn complete(&mut self) -> io::Result<u64> {
        self.line_start(self.len)
    }

    fn before(&mut self, end: u64) -> io::Result<Part> {
        let from = end.saturating_sub(STEP);
        let mut bytes = self.bytes(from, end)?;
        let mut start = from;
        if from > 0 {
            // The newline of the last line does not start another one.
            let inside = &bytes[..bytes.len().saturating_sub(1)];
            if let Some(i) = inside.iter().position(|&b| b == b'\n') {
                bytes.drain(..=i);
                start = from + i as u64 + 1;
            } else {
                start = self.line_start(end - 1)?;
                bytes = if end - start > LINE_LIMIT {
                    vec![]
                } else {
                    self.bytes(start, end)?
                };
            }
        }
        Ok(Part { start, end, bytes })
    }

    fn after(&mut self, start: u64) -> io::Result<Part> {
        let mut bytes = vec![];
        let mut at = start;
        while at < self.len {
            let to = (at + STEP).min(self.len);
            let more = self.bytes(at, to)?;
            let newline = |b: &u8| *b == b'\n';
            if at - start > LINE_LIMIT {
                // Look only for the end of a line that is not kept.
                bytes = vec![];
                if let Some(i) = more.iter().position(newline) {
                    let end = at + i as u64 + 1;
                    return Ok(Part { start, end, bytes });
                }
            } else if let Some(i) = more.iter().rposition(newline) {
                bytes.extend_from_slice(&more[..=i]);
                let end = at + i as u64 + 1;
                return Ok(Part { start, end, bytes });
            } else {
                bytes.extend(more);
            }
            at = to;
        }
        Ok(Part {
            start,
            end: start,
            bytes: vec![],
        })
    }

    pub fn older(&mut self, end: u64, format: &dyn Format) -> io::Result<(u64, Vec<Line>)> {
        let part = self.before(end)?;
        Ok((part.start, part.lines(format)))
    }

    pub fn newer(&mut self, start: u64, format: &dyn Format) -> io::Result<(u64, Vec<Line>)> {
        let part = self.after(start)?;
        Ok((part.end, part.lines(format)))
    }

    /// The nearest line before `from` that `wanted` accepts, or after it.
    pub fn search(
        &mut self,
        from: u64,
        back: bool,
        end: u64,
        cancel: &AtomicBool,
        wanted: impl Fn(&[u8]) -> bool,
    ) -> io::Result<Option<u64>> {
        let mut at = from;
        while if back { at > 0 } else { at < end } {
            let part = if back {
                self.before(at)?
            } else {
                self.after(at)?
            };
            if !back && part.end == at {
                break;
            }
            let mut lines: Vec<_> = part.split().collect();
            if back {
                lines.reverse();
            }
            for (start, line) in lines {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                if wanted(line) {
                    return Ok(Some(start));
                }
            }
            at = if back { part.start } else { part.end };
        }
        Ok(None)
    }
}

impl Part {
    fn split(&self) -> impl Iterator<Item = (u64, &[u8])> {
        let mut at = self.start;
        self.bytes
            .split_inclusive(|&b| b == b'\n')
            .map(move |line| {
                let start = at;
                at += line.len() as u64;
                (start, line)
            })
    }

    fn lines(&self, format: &dyn Format) -> Vec<Line> {
        if self.bytes.is_empty() && self.end > self.start {
            return vec![Line {
                at: self.start,
                events: None,
            }];
        }
        let decode = |(at, line)| {
            let events = decode(line, format)?;
            Some(Line { at, events })
        };
        self.split().filter_map(decode).collect()
    }
}

/// None when there is nothing to show, and a None inside when it is unknown.
fn decode(line: &[u8], format: &dyn Format) -> Option<Option<Vec<Event>>> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let Ok(record) = serde_json::from_slice(line) else {
        return Some(None);
    };
    match format.decode(&record) {
        Decoded::Events(events) => Some(Some(events)),
        Decoded::Hidden => None,
        Decoded::Unknown => Some(None),
    }
}

/// Whether a line has `query`, given in lower case, in what it shows.
pub fn has(line: &[u8], query: &str, format: &dyn Format) -> bool {
    // JSON writes these characters as they are, so most lines need no parsing.
    let plain = query.bytes().all(|b| b.is_ascii_alphanumeric());
    if plain && !holds(line, query.as_bytes()) {
        return false;
    }
    let Some(Some(events)) = decode(line, format) else {
        return false;
    };
    shows(&events, query)
}

pub fn shows(events: &[Event], query: &str) -> bool {
    let holds = |s: &str| s.len() <= 2 * TEXT_LIMIT && s.to_lowercase().contains(query);
    events.iter().any(|event| match event {
        Event::User(s) | Event::Answer(s) | Event::Thinking(s) => holds(s),
        Event::Call {
            name,
            summary,
            input,
            diff,
            ..
        } => holds(name) || holds(summary) || holds(input) || holds(diff),
        Event::Result { text, diff, .. } => holds(text) || holds(diff),
        Event::Edit { diff, .. } => holds(diff),
        Event::Note(s) | Event::Error(s) => holds(s),
        Event::Usage { .. } => false,
    })
}

fn holds(line: &[u8], query: &[u8]) -> bool {
    line.windows(query.len())
        .any(|part| part.eq_ignore_ascii_case(query))
}

/// Whether the line starts a turn.
pub fn starts_turn(line: &[u8], format: &dyn Format) -> bool {
    (holds(line, b"user") || holds(line, b"queued_command"))
        && decode(line, format)
            .flatten()
            .is_some_and(|events| asks(&events))
}

pub fn asks(events: &[Event]) -> bool {
    events.iter().any(|e| matches!(e, Event::User(_)))
}
