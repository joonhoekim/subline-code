//! A patch as files, hunks and lines with the numbers of both sides. The
//! parser accepts what `git diff` and `git show` write, also when the output
//! stops anywhere, and never fails: what it cannot read is left out.
pub mod shape;

use crate::{notes::Side, sessions::reorders};
use std::{
    ffi::OsString,
    ops::Range,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

/// The part of a longer line that is kept.
const MAX_LINE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    Conflicted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Text,
    Binary,
    /// The lines name the commits, not text of a file.
    Submodule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub change: Change,
    /// The number on the old side. In a conflict that is our version.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// What to draw, without tabs and control characters.
    pub text: Box<str>,
    /// The text of the file, when it is not what is drawn.
    source: Option<Box<str>>,
    /// The old text of a line whose white space changed, when such changes
    /// are hidden.
    before: Option<Box<str>>,
    /// The markers of a conflict, one for each parent.
    pub marks: Option<Box<str>>,
    /// False for the last line of a file that does not end in a newline.
    pub newline: bool,
    /// The line on the other side that this one replaces.
    pub pair: Option<u32>,
}

impl Line {
    pub fn code(&self) -> &str {
        self.source.as_deref().unwrap_or(&self.text)
    }

    /// Whether `code` is all there is: a long line is cut, and bytes that are
    /// not UTF-8 are replaced, so that two lines can look the same.
    fn exact(&self) -> bool {
        let code = self.code();
        // A cut line may have lost some \r at its end.
        code.len() < MAX_LINE - 4 && !code.contains(char::REPLACEMENT_CHARACTER)
    }

    /// The text of the file on one side.
    pub fn on(&self, side: Side) -> &str {
        match (&self.before, side) {
            (Some(before), Side::Old) => before,
            _ => self.code(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    /// First line and count on each side.
    pub old: (u32, u32),
    pub new: (u32, u32),
    /// The function or section that git names after the numbers.
    pub heading: String,
    pub lines: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub path: PathBuf,
    /// The name before a rename or copy.
    pub from: Option<PathBuf>,
    pub status: Status,
    pub content: Content,
    /// Old and new mode, when the patch names a change of it.
    pub modes: Option<(String, String)>,
    pub similarity: Option<u8>,
    pub hunks: Vec<Hunk>,
    pub lines: Vec<Line>,
    pub added: usize,
    pub removed: usize,
    /// Lines whose change is only white space and is not shown.
    pub hidden: usize,
    /// Lines below the last hunk, once the whole file was read.
    rest: Option<u32>,
    /// More of the file was asked for than can be read.
    pub too_large: bool,
    /// The patch is all there is, with no file behind it.
    pub fixed: bool,
    /// Changes when the reader would see something else.
    pub hash: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub files: Vec<File>,
    /// Part of the output is missing.
    pub truncated: bool,
}

/// FNV-1a. Saved marks compare it, so it must not depend on the build.
#[derive(Clone, Copy)]
pub struct Hash(u64);

impl Default for Hash {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hash {
    pub fn add(&mut self, bytes: &[u8]) -> &mut Self {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        self
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

/// The drawn text of a line and its source when that differs.
pub fn display(bytes: &[u8]) -> (Box<str>, Option<Box<str>>) {
    let cut = bytes.len() > MAX_LINE;
    let source = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_LINE)]);
    let source = source.trim_end_matches('\r');
    let odd = |c: char| c.is_control() || reorders(c);
    if !cut && !source.contains(odd) {
        return (source.into(), None);
    }
    let mut text = source.replace('\t', "    ").replace(odd, "�");
    if cut {
        text.push('…');
    }
    (text.into(), Some(source.into()))
}

/// A name in a header: quoted with C escapes when it has unusual bytes, and
/// followed by a tab when it has a space.
pub fn name(field: &[u8]) -> Vec<u8> {
    let Some(quoted) = field.strip_prefix(b"\"") else {
        return field.strip_suffix(b"\t").unwrap_or(field).to_vec();
    };
    unquote(quoted).0
}

/// The name and what follows the closing quote.
fn unquote(mut rest: &[u8]) -> (Vec<u8>, &[u8]) {
    let mut out = vec![];
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match b {
            b'"' => break,
            b'\\' => {
                let Some((&c, tail)) = rest.split_first() else {
                    break;
                };
                rest = tail;
                out.push(match c {
                    b'a' => 7,
                    b'b' => 8,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 11,
                    b'f' => 12,
                    b'r' => b'\r',
                    b'0'..=b'3' => {
                        let mut value = c - b'0';
                        for _ in 0..2 {
                            if let Some((&d @ b'0'..=b'7', tail)) = rest.split_first() {
                                value = value * 8 + (d - b'0');
                                rest = tail;
                            }
                        }
                        value
                    }
                    c => c,
                });
            }
            b => out.push(b),
        }
    }
    (out, rest)
}

fn path(bytes: Vec<u8>) -> PathBuf {
    OsString::from_vec(bytes).into()
}

/// The path after the `a/` or `b/` of a header. None for /dev/null.
fn sided(field: &[u8]) -> Option<PathBuf> {
    let name = name(field);
    (name != b"/dev/null").then(|| path(name.get(2..).unwrap_or_default().to_vec()))
}

/// The common name of `diff --git a/NAME b/NAME`. Headers with two names
/// repeat them on lines of their own.
fn same_name(fields: &[u8]) -> PathBuf {
    if let Some(quoted) = fields.strip_prefix(b"\"") {
        return path(unquote(quoted).0.get(2..).unwrap_or_default().to_vec());
    }
    // Both halves are "x/NAME", separated by one space.
    let half = fields.len().saturating_sub(1) / 2;
    path(fields.get(2..half).unwrap_or_default().to_vec())
}

struct Lines<'a>(&'a [u8]);

impl<'a> Lines<'a> {
    fn peek(&self) -> Option<&'a [u8]> {
        (!self.0.is_empty()).then(|| {
            let end = self.0.iter().position(|&b| b == b'\n');
            &self.0[..end.unwrap_or(self.0.len())]
        })
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        let line = self.peek()?;
        self.0 = self.0.get(line.len() + 1..).unwrap_or_default();
        Some(line)
    }
}

impl File {
    pub fn new(path: PathBuf, status: Status) -> Self {
        Self {
            path,
            from: None,
            status,
            content: Content::Text,
            modes: None,
            similarity: None,
            hunks: vec![],
            lines: vec![],
            added: 0,
            removed: 0,
            hidden: 0,
            rest: None,
            too_large: false,
            fixed: false,
            hash: 0,
        }
    }

    /// A file git does not track yet, as the patch that adds it.
    pub fn untracked(path: PathBuf, text: &[u8]) -> Self {
        let mut file = Self::new(path, Status::Added);
        if text[..text.len().min(8000)].contains(&0) {
            file.content = Content::Binary;
        } else if !text.is_empty() {
            let mut hunk = Parser::default();
            for line in text.split_inclusive(|&b| b == b'\n') {
                let bare = line.strip_suffix(b"\n");
                hunk.push(&mut file, b"+", bare.unwrap_or(line));
                file.lines.last_mut().unwrap().newline = bare.is_some();
            }
            let count = file.lines.len() as u32;
            file.hunks.push(Hunk {
                old: (0, 0),
                new: (1, count),
                heading: String::new(),
                lines: 0..file.lines.len(),
            });
        }
        file.finish(text);
        file
    }

    /// Git deletes and adds a file that becomes a link or a submodule. For
    /// the reader it is one file, and marks go by its name.
    fn is_replaced_by(&self, new: &Self) -> bool {
        (self.status, new.status) == (Status::Deleted, Status::Added) && self.path == new.path
    }

    fn replace(&mut self, new: Self, modes: (String, String), raw: &[u8]) {
        let base = self.lines.len();
        self.status = Status::Modified;
        self.modes = Some(modes);
        if new.content != Content::Text {
            self.content = new.content;
        }
        self.lines.extend(new.lines);
        self.hunks.extend(new.hunks.into_iter().map(|hunk| Hunk {
            lines: hunk.lines.start + base..hunk.lines.end + base,
            ..hunk
        }));
        self.finish(raw);
    }

    /// Take the hunks of a later change of the same file.
    pub fn append(&mut self, new: Self) {
        let base = self.lines.len();
        if new.status == Status::Deleted {
            self.status = new.status;
        }
        self.added += new.added;
        self.removed += new.removed;
        let mut lines = new.lines;
        for line in &mut lines {
            line.pair = line.pair.map(|at| at + base as u32);
        }
        self.lines.extend(lines);
        self.hunks.extend(new.hunks.into_iter().map(|hunk| Hunk {
            lines: hunk.lines.start + base..hunk.lines.end + base,
            ..hunk
        }));
        self.hash = Hash(self.hash).add(&new.hash.to_le_bytes()).finish();
    }

    fn finish(&mut self, raw: &[u8]) {
        let mut hash = Hash::default();
        let mode = |m: &Option<(String, String)>| m.as_ref().map(|(a, b)| format!("{a} {b}"));
        hash.add(self.path.as_os_str().as_encoded_bytes())
            .add(&[0, self.status as u8, self.content as u8])
            .add(mode(&self.modes).unwrap_or_default().as_bytes());
        if self.content == Content::Binary {
            hash.add(raw);
        }
        for line in &self.lines {
            hash.add(&[line.change as u8, u8::from(line.newline)])
                .add(line.code().as_bytes())
                .add(b"\n");
        }
        self.hash = hash.finish();
        let count = |change| self.lines.iter().filter(|l| l.change == change).count();
        (self.added, self.removed) = (count(Change::Added), count(Change::Removed));
        self.pair();
    }

    fn pair(&mut self) {
        for line in &mut self.lines {
            line.pair = None;
        }
        for hunk in &self.hunks {
            let mut at = hunk.lines.start;
            while at < hunk.lines.end {
                let run = |from: usize, change| {
                    self.lines[from..hunk.lines.end]
                        .iter()
                        .take_while(|l| l.change == change)
                        .count()
                };
                let old = run(at, Change::Removed);
                let new = run(at + old, Change::Added);
                for i in 0..old.min(new) {
                    self.lines[at + i].pair = Some((at + old + i) as u32);
                    self.lines[at + old + i].pair = Some((at + i) as u32);
                }
                at += (old + new).max(1);
            }
        }
    }
}

/// The next line number of each parent and of the result.
#[derive(Default)]
struct Parser {
    old: Vec<u32>,
    new: u32,
}

impl Parser {
    fn push(&mut self, file: &mut File, marks: &[u8], text: &[u8]) {
        if self.old.is_empty() {
            (self.old, self.new) = (vec![1], 1);
        }
        let removed = marks.contains(&b'-');
        let change = if removed {
            Change::Removed
        } else if marks.contains(&b'+') {
            Change::Added
        } else {
            Change::Context
        };
        let mut old = None;
        for (i, next) in self.old.iter_mut().enumerate() {
            // A parent has the lines it removes, and in the result those
            // that it does not add.
            let mark = marks.get(i).copied().unwrap_or(b' ');
            if mark == if removed { b'-' } else { b' ' } {
                if i == 0 {
                    old = Some(*next);
                }
                *next = next.saturating_add(1);
            }
        }
        let new = (!removed).then(|| {
            let at = self.new;
            self.new = at.saturating_add(1);
            at
        });
        let (text, source) = display(text);
        file.lines.push(Line {
            change,
            old,
            new,
            text,
            source,
            before: None,
            marks: (self.old.len() > 1).then(|| String::from_utf8_lossy(marks).into()),
            newline: true,
            pair: None,
        });
    }
}

/// `@@ -1,2 +3 @@ heading`, with one more @ and one more range for each
/// further parent of a conflict.
fn ranges(line: &[u8]) -> Option<(Vec<(u32, u32)>, String)> {
    let parents = line.iter().take_while(|&&b| b == b'@').count() - 1;
    let text = String::from_utf8_lossy(line);
    let marker = "@".repeat(parents + 1);
    let (numbers, heading) = text.strip_prefix(&*marker)?.split_once(&*marker)?;
    let ranges = numbers
        .split_whitespace()
        .map(|range| {
            let range = range.trim_start_matches(['-', '+']);
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            Some((start.parse().ok()?, count.parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    let heading = display(heading.trim().as_bytes()).0.into();
    (parents > 0 && ranges.len() == parents + 1).then_some((ranges, heading))
}

fn hunk(file: &mut File, lines: &mut Lines, limit: usize) -> bool {
    let Some((ranges, heading)) = lines.next().and_then(ranges) else {
        return true;
    };
    let (new, old) = ranges.split_last().unwrap();
    let start = file.lines.len();
    let mut parser = Parser {
        old: old.iter().map(|r| r.0).collect(),
        new: new.0,
    };
    // The numbers decide what belongs to the hunk. The text of a removed line
    // can look like a header.
    let end = |(start, count): (u32, u32)| start.saturating_add(count);
    let mut complete = true;
    while parser.new < end(*new) || parser.old.iter().zip(old).any(|(at, r)| *at < end(*r)) {
        if file.lines.len() >= limit {
            complete = false;
            break;
        }
        let Some(line) = lines.next() else {
            complete = false;
            break;
        };
        if line.starts_with(b"\\") {
            no_newline(file);
            continue;
        }
        let (marks, text) = line.split_at(line.len().min(old.len()));
        if marks.iter().any(|b| !b" +-".contains(b)) {
            complete = false;
            break;
        }
        parser.push(file, marks, text);
    }
    while lines.peek().is_some_and(|l| l.starts_with(b"\\")) {
        lines.next();
        no_newline(file);
    }
    file.hunks.push(Hunk {
        old: old[0],
        new: *new,
        heading,
        lines: start..file.lines.len(),
    });
    complete
}

fn no_newline(file: &mut File) {
    if let Some(last) = file.lines.last_mut() {
        last.newline = false;
    }
}

impl Patch {
    /// Read at most `limit` lines of text.
    pub fn parse(bytes: &[u8], limit: usize) -> Self {
        let mut lines = Lines(bytes);
        let mut patch = Self::default();
        let mut total = 0;
        // The mode of the last file, if it was deleted.
        let mut former = String::new();
        while let Some(line) = lines.next() {
            let text = |prefix: &str| line.strip_prefix(prefix.as_bytes());
            let mut file = if let Some(names) = text("diff --git ") {
                File::new(same_name(names), Status::Modified)
            } else if let Some(path_) = text("diff --cc ").or_else(|| text("diff --combined ")) {
                File::new(path(name(path_)), Status::Conflicted)
            } else {
                if let Some(path_) = text("* Unmerged path ") {
                    let mut file = File::new(path(name(path_)), Status::Conflicted);
                    file.finish(&[]);
                    patch.files.push(file);
                }
                continue;
            };
            let raw = lines.0;
            let mut mode = String::new();
            let complete = patch_file(&mut file, &mut lines, limit - total, &mut mode);
            total += file.lines.len();
            let raw = &raw[..raw.len() - lines.0.len()];
            match patch.files.last_mut() {
                Some(old) if old.is_replaced_by(&file) => {
                    old.replace(file, (former, mode.clone()), raw)
                }
                _ => {
                    file.finish(raw);
                    patch.files.push(file);
                }
            }
            former = mode;
            if !complete {
                patch.truncated = true;
                break;
            }
        }
        patch
    }

    #[cfg(test)]
    pub fn text(&self) -> Vec<String> {
        let lines = self.files.iter().flat_map(|f| &f.lines);
        lines
            .map(|l| {
                let mark = match l.change {
                    Change::Context => ' ',
                    Change::Removed => '-',
                    Change::Added => '+',
                };
                format!("{mark}{}", l.text)
            })
            .collect()
    }
}

/// Everything below the first header line. `whole` is the mode of a new or deleted
/// file. False when the output ends early.
fn patch_file(file: &mut File, lines: &mut Lines, limit: usize, whole: &mut String) -> bool {
    let string = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let mut old_mode = String::new();
    while let Some(line) = lines.peek() {
        if line.starts_with(b"diff ") || line.starts_with(b"* Unmerged path ") {
            break;
        }
        if line.starts_with(b"@@") {
            if !hunk(file, lines, limit) {
                return false;
            }
            continue;
        }
        lines.next();
        let text = |prefix: &str| line.strip_prefix(prefix.as_bytes());
        if let Some(mode) = text("old mode ") {
            old_mode = string(mode);
        } else if let Some(mode) = text("new mode ") {
            file.modes = Some((std::mem::take(&mut old_mode), string(mode)));
        } else if let Some(modes) = text("mode ") {
            let modes = string(modes);
            if let Some((old, new)) = modes.split_once("..") {
                file.modes = Some((old.into(), new.into()));
            }
        } else if let Some(mode) = text("new file mode ") {
            submodule(file, mode);
            *whole = string(mode);
            if file.status != Status::Conflicted {
                file.status = Status::Added;
            }
        } else if let Some(mode) = text("deleted file mode ") {
            submodule(file, mode);
            *whole = string(mode);
            if file.status != Status::Conflicted {
                file.status = Status::Deleted;
            }
        } else if let Some(from) = text("rename from ") {
            (file.from, file.status) = (Some(path(name(from))), Status::Renamed);
        } else if let Some(from) = text("copy from ") {
            (file.from, file.status) = (Some(path(name(from))), Status::Copied);
        } else if let Some(to) = text("rename to ").or_else(|| text("copy to ")) {
            file.path = path(name(to));
        } else if let Some(percent) = text("similarity index ") {
            file.similarity = string(percent).trim_end_matches('%').parse().ok();
        } else if let Some(index) = text("index ") {
            submodule(file, index);
        } else if text("Binary files ").is_some() || line == b"GIT binary patch" {
            file.content = Content::Binary;
        } else if file.status != Status::Conflicted
            && let Some(side) = text("--- ").or_else(|| text("+++ "))
            && let Some(name) = sided(side)
            && file.from.is_none()
        {
            file.path = name;
        }
    }
    true
}

fn submodule(file: &mut File, field: &[u8]) {
    if field.ends_with(b"160000") {
        file.content = Content::Submodule;
    }
}

/// The former name, when it is another one.
pub fn renamed(file: &File) -> Option<&Path> {
    file.from.as_deref().filter(|from| *from != file.path)
}

#[cfg(test)]
#[path = "patch/tests.rs"]
mod tests;
