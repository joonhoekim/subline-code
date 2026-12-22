//! CSV and TSV files as a table. A thread notes where every few records start,
//! and the window holds only the records around the ones on screen, so a file
//! of any size opens at once and scrolls without being read again.
use super::{FileStamp, Preview, Stamp, check_path, clean};
use crate::theme;
use ratatui::{Frame, layout::Rect, style::Style, text::Line};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use unicode_width::UnicodeWidthStr;

/// A record is found by reading on from the last noted one.
const EVERY: usize = 64;
/// Bytes that one pass reads, so that the first rows show at once and the
/// count grows while a large file is read.
const PASS: usize = 24 << 20;
const FIRST: usize = 1 << 20;
/// A quote that is never closed must not take the rest of the file with it.
const RECORD: u64 = 1 << 20;
/// Records kept around the ones on screen.
const AROUND: usize = 300;
/// Letters of a field that are kept, and the widest column.
const FIELD: usize = 200;
const WIDEST: usize = 40;
/// A file without line breaks is one record of millions of fields.
const COLUMNS: usize = 1000;

pub fn is(path: &Path) -> bool {
    let end = path.extension().and_then(|e| e.to_str());
    end.is_some_and(|e| {
        ["csv", "tsv", "tab"]
            .iter()
            .any(|k| e.eq_ignore_ascii_case(k))
    })
}

/// Finds the ends of records. A line break inside quotes does not end one.
#[derive(Clone, Copy, Debug, Default)]
struct Scan {
    quoted: bool,
    /// A quote here opens a quoted part: at the start of a field, and right
    /// after the quote that closed one.
    fresh: bool,
    size: u64,
}

impl Scan {
    fn new() -> Self {
        Self {
            fresh: true,
            ..Default::default()
        }
    }

    /// True after the last byte of a record.
    fn step(&mut self, byte: u8, separator: u8) -> bool {
        self.size += 1;
        if self.quoted && self.size < RECORD {
            if byte == b'"' {
                (self.quoted, self.fresh) = (false, true);
            }
            return false;
        }
        match byte {
            b'\n' => {
                *self = Self::new();
                return true;
            }
            b'"' if self.fresh => self.quoted = true,
            _ => {}
        }
        self.fresh = byte == separator;
        false
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Index {
    separator: u8,
    /// Where every `EVERY`th record starts.
    starts: Vec<u64>,
    /// Records that end before `read`.
    records: usize,
    read: u64,
    size: u64,
    /// The bytes before `read`. They tell a file that only grew from another.
    tail: Vec<u8>,
}

/// Bytes at the end of what was read that have to be the same.
const TAIL: u64 = 256;

fn tail(file: &mut File, read: u64) -> io::Result<Vec<u8>> {
    let from = read.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = vec![];
    file.take(read - from).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Index {
    /// Take in that rows were added at the end, as a program that writes a log
    /// does. The rest of a large file is not read again then.
    fn grown(mut self: Arc<Self>, file: &mut File, size: u64) -> Option<Arc<Self>> {
        let whole = self.tail.ends_with(b"\n");
        if !whole || size <= self.size || tail(file, self.read).ok()? != self.tail {
            return None;
        }
        let index = Arc::make_mut(&mut self);
        // A start is noted only when a record follows.
        if index.records.is_multiple_of(EVERY) && index.read == index.size {
            index.starts.push(index.read);
        }
        index.size = size;
        Some(self)
    }

    fn complete(&self) -> bool {
        self.read >= self.size
    }
}

/// Records that were read, the first of them by its number.
#[derive(Clone, Debug, Default)]
struct Part {
    first: usize,
    rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Table {
    stamp: FileStamp,
    /// The state of the file that this was read for. The file can be newer.
    asked: FileStamp,
    index: Arc<Index>,
    heading: Vec<String>,
    widths: Vec<u16>,
    part: Part,
    error: Option<String>,
}

/// What a thread should read for a table on screen.
pub(crate) struct Wanted {
    path: PathBuf,
    /// The state of the file that `index` belongs to.
    stamp: FileStamp,
    asked: FileStamp,
    index: Option<Arc<Index>>,
    from: usize,
    known: Option<(Vec<String>, Vec<u16>)>,
}

impl Preview {
    pub fn is_table(&self) -> bool {
        self.error.is_none() && is(&self.path)
    }

    pub fn shows_table(&self) -> bool {
        self.view().rendered && self.is_table()
    }

    /// What a thread should read for the rows on screen.
    pub(crate) fn table_wanted(&self) -> Option<Wanted> {
        if !self.shows_table() || self.area.get().is_empty() {
            return None;
        }
        let height = self.height.get();
        match &*self.table.borrow() {
            Some(table) => table.wanted(&self.path, self.stamp, self.top(), height),
            None => Some(Table::first(&self.path, self.stamp, self.top())),
        }
    }

    pub(crate) fn install_table(&self, table: Table) -> bool {
        let same = table.asked == self.stamp;
        if same {
            self.table.replace(Some(table));
        }
        same
    }

    pub(super) fn scroll_table(&self, delta: i32) {
        if let Some(table) = &*self.table.borrow() {
            // The rest is still being counted.
            let last = if table.index.complete() || delta > 0 {
                table
                    .count()
                    .saturating_sub(self.height.get().saturating_sub(1))
            } else {
                usize::MAX
            };
            let top = self.top().saturating_add_signed(delta as isize);
            self.top.set(top.min(last));
        }
    }

    pub fn table_columns(&self) -> usize {
        let table = self.table.borrow();
        table.as_ref().map_or(0, Table::columns)
    }

    pub fn table_status(&self) -> Option<String> {
        self.table.borrow().as_ref().map(Table::status)
    }

    pub(super) fn draw_table(&self, f: &mut Frame, area: Rect) {
        self.height.set(area.height.into());
        // A line that was asked for is about the record of that number. The
        // other goal is the place of the tab itself.
        if let Some(goal) = self.goal.take()
            && goal.line != self.top()
        {
            self.top.set(goal.line.saturating_sub(1));
        }
        self.scroll_table(0);
        match &*self.table.borrow() {
            Some(table) => table.draw(f, area, self.top(), self.view().left),
            None => f.render_widget(Line::styled("  Reading…", theme::get().muted), area),
        }
    }
}

/// The separator that the first line has most of.
fn separator(path: &Path, head: &[u8]) -> u8 {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
    {
        return b'\t';
    }
    let line = head.split(|&b| b == b'\n').next().unwrap_or_default();
    let count = |separator: u8| {
        let mut quoted = false;
        let outside = line.iter().filter(|&&b| {
            quoted ^= b == b'"';
            b == separator && !quoted
        });
        outside.count()
    };
    // The first of those that are as frequent.
    let ways = b",;\t|".iter().copied().rev();
    ways.max_by_key(|&b| count(b)).unwrap_or(b',')
}

fn fields(record: &[u8], separator: u8) -> Vec<String> {
    let mut out = vec![];
    let mut field: Vec<u8> = vec![];
    let mut quoted = false;
    let mut fresh = true;
    let mut bytes = record.iter().copied().peekable();
    let push = |field: &mut Vec<u8>, out: &mut Vec<String>| {
        let text = String::from_utf8_lossy(field);
        let cut = text.char_indices().nth(FIELD).map(|(at, _)| at);
        let short = &text[..cut.unwrap_or(text.len())];
        let mut text = clean(&short.replace("\r\n", "⏎").replace(['\n', '\r'], "⏎"));
        if cut.is_some() {
            text.push('…');
        }
        out.push(text);
        field.clear();
    };
    while let Some(byte) = bytes.next() {
        if out.len() == COLUMNS {
            return out;
        }
        match byte {
            b'"' if quoted && bytes.peek() == Some(&b'"') => {
                bytes.next();
                field.push(b'"');
            }
            b'"' if quoted => quoted = false,
            b'"' if fresh => quoted = true,
            _ if byte == separator && !quoted => {
                push(&mut field, &mut out);
                fresh = true;
                continue;
            }
            _ => field.push(byte),
        }
        fresh = false;
    }
    push(&mut field, &mut out);
    out
}

pub(crate) fn open(path: &Path) -> io::Result<(File, FileStamp, u64)> {
    check_path(path)?;
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    let size = meta.len();
    Ok((file, FileStamp(Some(Stamp::of(meta))), size))
}

/// Read `count` records from a noted start, with the rest of the last one cut
/// off when the file ends inside it.
fn records(
    file: &mut File,
    index: &Index,
    first: usize,
    count: usize,
) -> io::Result<Vec<Vec<String>>> {
    let near = (first / EVERY).min(index.starts.len().saturating_sub(1));
    let Some(&start) = index.starts.get(near) else {
        return Ok(vec![]);
    };
    let mut skip = first - near * EVERY;
    file.seek(SeekFrom::Start(start))?;
    let mut file = io::BufReader::with_capacity(1 << 16, file);
    let mut rows = vec![];
    let (mut scan, mut record) = (Scan::new(), vec![]);
    let mut left = index.read - start;
    while rows.len() < count && left > 0 {
        let buffer = io::BufRead::fill_buf(&mut file)?;
        if buffer.is_empty() {
            break;
        }
        let size = buffer.len().min(left.min(usize::MAX as u64) as usize);
        for &byte in &buffer[..size] {
            let ended = scan.step(byte, index.separator);
            if skip == 0 && record.len() < RECORD as usize {
                record.push(byte);
            }
            if ended {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                rows.push(row(&record, index.separator));
                record.clear();
                if rows.len() == count {
                    break;
                }
            }
        }
        left -= size as u64;
        io::BufRead::consume(&mut file, size);
    }
    if !record.is_empty() && rows.len() < count {
        rows.push(row(&record, index.separator));
    }
    Ok(rows)
}

fn row(record: &[u8], separator: u8) -> Vec<String> {
    let record = record.strip_suffix(b"\n").unwrap_or(record);
    fields(record.strip_suffix(b"\r").unwrap_or(record), separator)
}

/// Note the starts of more records. A pass ends after a whole record.
fn extend(file: &mut File, index: &mut Index, most: usize) -> io::Result<()> {
    file.seek(SeekFrom::Start(index.read))?;
    let mut buffer = vec![0; 1 << 18];
    let (mut scan, mut at, mut done) = (Scan::new(), index.read, 0);
    // The file can grow while it is read. The next stamp brings the rest.
    'pass: while at < index.size {
        let room = buffer.len().min((index.size - at) as usize);
        let count = file.read(&mut buffer[..room])?;
        if count == 0 {
            index.size = at;
            break;
        }
        for (i, &byte) in buffer[..count].iter().enumerate() {
            if scan.step(byte, index.separator) {
                index.records += 1;
                index.read = at + i as u64 + 1;
                if index.records.is_multiple_of(EVERY) && index.read < index.size {
                    index.starts.push(index.read);
                }
                if done + i >= most {
                    break 'pass;
                }
            }
        }
        at += count as u64;
        done += count;
    }
    if at >= index.size && index.read < index.size {
        // The last record has no line break.
        index.records += 1;
        index.read = index.size;
    }
    index.tail = tail(file, index.read)?;
    Ok(())
}

impl Wanted {
    pub fn read(self) -> Table {
        let (stamp, asked) = (self.stamp, self.asked);
        let index = self.index.clone();
        self.load().unwrap_or_else(|error| Table {
            stamp,
            asked,
            index: index.unwrap_or_else(|| {
                Arc::new(Index {
                    separator: b',',
                    starts: vec![],
                    records: 0,
                    read: 0,
                    size: 0,
                    tail: vec![],
                })
            }),
            heading: vec![],
            widths: vec![],
            part: Part::default(),
            error: Some(format!("Cannot read the table · {error}")),
        })
    }

    fn load(self) -> io::Result<Table> {
        let (mut file, stamp, size) = open(&self.path)?;
        let same = |a: Stamp, b: Stamp| (a.device, a.inode) == (b.device, b.inode);
        let kept = match (self.index, stamp.0, self.stamp.0) {
            (Some(index), ..) if stamp == self.stamp => Some(index),
            (Some(index), Some(new), Some(old)) if same(new, old) => index.grown(&mut file, size),
            _ => None,
        };
        let fresh = kept.is_none();
        let mut index = match kept {
            Some(index) => index,
            None => {
                let mut head = vec![];
                (&mut file).take(64 * 1024).read_to_end(&mut head)?;
                let mark = if head.starts_with(b"\xef\xbb\xbf") {
                    3
                } else {
                    0
                };
                Arc::new(Index {
                    separator: separator(&self.path, &head[mark as usize..]),
                    starts: if size > mark { vec![mark] } else { vec![] },
                    records: 0,
                    read: mark,
                    size,
                    tail: vec![],
                })
            }
        };
        if !index.complete() {
            extend(
                &mut file,
                Arc::make_mut(&mut index),
                if fresh { FIRST } else { PASS },
            )?;
        }
        let first = self.from.min(index.records.saturating_sub(1));
        let first = first.saturating_sub(AROUND).max(1);
        let rows = records(&mut file, &index, first, 3 * AROUND)?;
        let (heading, widths) = match self.known.filter(|_| !fresh) {
            Some(known) => known,
            None => {
                let heading = records(&mut file, &index, 0, 1)?.pop().unwrap_or_default();
                let widths = widths(&heading, &rows);
                (heading, widths)
            }
        };
        Ok(Table {
            stamp,
            asked: self.asked,
            index,
            heading,
            widths,
            part: Part { first, rows },
            error: None,
        })
    }
}

/// Wide enough for the first rows. Later rows are cut, so that the columns do
/// not move while the table scrolls.
fn widths(heading: &[String], rows: &[Vec<String>]) -> Vec<u16> {
    let columns = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .max(heading.len());
    let mut widths = vec![2; columns];
    for row in std::iter::once(heading).chain(rows.iter().map(Vec::as_slice)) {
        for (width, field) in widths.iter_mut().zip(row) {
            *width = field.width().clamp(*width, WIDEST);
        }
    }
    widths.into_iter().map(|w| w as u16).collect()
}

impl Table {
    /// The records without the heading.
    pub fn count(&self) -> usize {
        self.index.records.saturating_sub(1)
    }

    pub fn columns(&self) -> usize {
        self.widths.len()
    }

    /// What is still to be read for `height` rows from `top` on, counted
    /// without the heading.
    pub fn wanted(
        &self,
        path: &Path,
        stamp: FileStamp,
        top: usize,
        height: usize,
    ) -> Option<Wanted> {
        let (from, to) = (top + 1, (top + 1 + height).min(self.index.records));
        let part = self.part.first..self.part.first + self.part.rows.len();
        let here = from >= to || part.start <= from && to <= part.end;
        let done = here && self.index.complete() || self.error.is_some();
        if done && self.asked == stamp {
            return None;
        }
        Some(Wanted {
            path: path.into(),
            stamp: self.stamp,
            asked: stamp,
            index: Some(self.index.clone()),
            from,
            known: Some((self.heading.clone(), self.widths.clone())),
        })
    }

    pub fn first(path: &Path, stamp: FileStamp, top: usize) -> Wanted {
        Wanted {
            path: path.into(),
            stamp,
            asked: stamp,
            index: None,
            from: top + 1,
            known: None,
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, top: usize, left: usize) {
        let p = theme::get();
        let mut lines = area.rows();
        let Some(head) = lines.next() else {
            return;
        };
        if let Some(error) = &self.error {
            f.render_widget(Line::styled(error.as_str(), Style::new().fg(p.red)), head);
            return;
        }
        let digits = self.index.records.to_string().len().max(2);
        let paint = |f: &mut Frame, row: Rect, number: String, fields: &[String], style: Style| {
            let out = f.buffer_mut();
            let (mut x, _) = out.set_stringn(row.x, row.y, number, row.width.into(), p.muted);
            for (i, &width) in self.widths.iter().enumerate().skip(left) {
                if x >= row.right() {
                    break;
                }
                let field = fields.get(i).map_or("", String::as_str);
                let room = width.min(row.right() - x);
                let text = crate::tree::fit(field, room);
                out.set_stringn(x, row.y, text, room.into(), style);
                x = x.saturating_add(width);
                if x < row.right() && i + 1 < self.widths.len() {
                    out.set_string(x, row.y, " │ ", p.rule);
                }
                x = x.saturating_add(3);
            }
        };
        f.buffer_mut().set_style(head, Style::new().bg(p.side));
        let style = Style::new().fg(p.mint).bold();
        paint(f, head, " ".repeat(digits + 3), &self.heading, style);
        for (row, n) in lines.zip(top + 1..self.index.records) {
            let fields = n
                .checked_sub(self.part.first)
                .and_then(|i| self.part.rows.get(i));
            let number = format!(" {n:>digits$}  ");
            match fields {
                Some(fields) => paint(f, row, number, fields, Style::new().fg(p.text)),
                None => {
                    let text = format!("{number}…");
                    f.render_widget(Line::styled(text, p.muted), row);
                }
            }
        }
    }

    pub fn status(&self) -> String {
        let more = if self.index.complete() { "" } else { "+" };
        let rows = if self.count() == 1 { "row" } else { "rows" };
        let columns = match self.columns() {
            COLUMNS.. => format!("first {COLUMNS} columns"),
            count => format!("{count} columns"),
        };
        format!("{}{more} {rows} · {columns}", self.count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    fn file(name: &str, text: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join(name);
        fs::write(&path, text).unwrap();
        (dir, path)
    }

    /// Read until nothing is left to read for these rows.
    fn table(path: &Path, top: usize) -> Table {
        let mut table = Table::first(path, FileStamp(None), top).read();
        while let Some(wanted) = table.wanted(path, table.asked, top, 20) {
            table = wanted.read();
        }
        table
    }

    fn shown(table: &Table, n: usize) -> Vec<&str> {
        let row = &table.part.rows[n + 1 - table.part.first];
        row.iter().map(String::as_str).collect()
    }

    #[test]
    fn quotes_hold_separators_line_breaks_and_quotes() {
        let text = "\u{feff}name,\"note, long\"\r\n한글,\"a\n\"\"b\"\"\"\r\nx,5\" pipe\n\nlast,1";
        let (_dir, path) = file("a.csv", text.as_bytes());
        let t = table(&path, 0);
        assert_eq!(t.heading, ["name", "note, long"]);
        assert_eq!(shown(&t, 0), ["한글", "a⏎\"b\""]);
        assert_eq!(shown(&t, 1), ["x", "5\" pipe"]);
        assert_eq!(shown(&t, 2), [""]);
        assert_eq!(shown(&t, 3), ["last", "1"]);
        assert_eq!(t.status(), "4 rows · 2 columns");
    }

    #[test]
    fn the_separator_is_the_one_the_heading_uses() {
        for (name, text) in [
            ("a.csv", "a;b;\"c,d,e\"\n1;2;3\n"),
            ("a.tsv", "a\tb\tc\n1\t2\t3"),
        ] {
            let (_dir, path) = file(name, text.as_bytes());
            assert_eq!(shown(&table(&path, 0), 0), ["1", "2", "3"]);
        }
    }

    #[test]
    fn an_open_quote_takes_a_limited_part_of_the_file() {
        let mut text = b"a,b\n1,\"open\n".to_vec();
        for i in 0..400_000 {
            text.extend(format!("{i},x\n").bytes());
        }
        let (_dir, path) = file("a.csv", &text);
        assert!(table(&path, 0).count() > 100_000);
    }

    #[test]
    fn a_file_without_line_breaks_is_one_short_record() {
        let (_dir, path) = file("a.csv", &b"12,".repeat(3 << 20));
        let t = table(&path, 0);
        assert_eq!(t.heading.len(), COLUMNS);
        assert_eq!(t.status(), "0 rows · first 1000 columns");
        // One field of that size is cut like any other.
        let (_dir, path) = file("a.csv", &vec![b'x'; 9 << 20]);
        assert_eq!(table(&path, 0).heading[0].chars().count(), FIELD + 1);
    }

    #[test]
    fn a_large_file_is_read_in_parts_and_any_row_is_found() {
        let mut text = b"number,twice\n".to_vec();
        let count = 1_000_000;
        for i in 0..count {
            text.extend(format!("{i},\"{}\"\n", 2 * i).bytes());
        }
        let (_dir, path) = file("a.csv", &text);
        let start = Instant::now();
        let first = Table::first(&path, FileStamp(None), 0).read();
        let first_time = start.elapsed();
        assert_eq!(shown(&first, 5), ["5", "10"]);
        assert!(!first.index.complete());
        let last = table(&path, count - 5);
        assert_eq!(last.count(), count);
        let row = (count - 1).to_string();
        assert_eq!(shown(&last, count - 1)[0], row);
        assert!(last.part.rows.len() <= 3 * AROUND);
        // The first rows never wait for the whole file.
        assert!(first_time < start.elapsed());
        eprintln!("first {first_time:?}, all {:?}", start.elapsed());
    }

    #[test]
    fn rows_that_are_added_do_not_have_the_rest_read_again() {
        for first in [3, EVERY - 1, EVERY, 200] {
            let rows = |n: std::ops::Range<usize>| n.map(|i| format!("{i},x\n"));
            let text = format!("a,b\n{}", rows(0..first).collect::<String>());
            let (_dir, path) = file("a.csv", text.as_bytes());
            let old = table(&path, 0);
            let mut out = File::options().append(true).open(&path).unwrap();
            let more: String = rows(first..first + 150).collect();
            io::Write::write_all(&mut out, more.as_bytes()).unwrap();
            let (mut read, stamp, size) = open(&path).unwrap();
            assert!(old.index.clone().grown(&mut read, size).is_some());
            let new = old.wanted(&path, stamp, first, 20).unwrap().read();
            assert_eq!(new.count(), first + 150);
            for n in [0, first, first + 149] {
                let row = n.to_string();
                assert_eq!(shown(&table(&path, n), n)[0], row);
                let part = new.wanted(&path, stamp, n, 1).map(Wanted::read);
                assert_eq!(shown(part.as_ref().unwrap_or(&new), n)[0], row);
            }
        }
    }

    #[test]
    fn a_changed_file_is_read_from_its_start() {
        let (_dir, path) = file("a.csv", b"a,b\n1,2\n");
        let old = table(&path, 0);
        fs::write(&path, "a,b,c\n1,2,3\n4,5,6\n").unwrap();
        let (_, stamp, _) = open(&path).unwrap();
        let new = old.wanted(&path, stamp, 0, 20).unwrap().read();
        assert_eq!((new.count(), new.columns()), (2, 3));
    }
}
