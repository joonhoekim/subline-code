//! The private file of a worktree's notes. Windows and commands share it, so
//! every change happens to the file as it is, under a lock.
use super::{Book, Note, Place, Sent, Side, Viewed, strs};
use crate::{
    changes::{
        follow::Text,
        load::{self, Scope},
        patch::{Hash, display},
    },
    files::renamed,
    state_file::{Directory, StateFile},
};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FILE: StateFile = StateFile {
    name: "notes.json",
    label: "Review notes",
    limit: 8 * 1024 * 1024,
};
/// In bytes. A longer remark belongs in a file.
pub const TEXT: usize = 16 * 1024;
/// Lines of code one note can copy.
pub const CODE: usize = 200;
const NOTES: usize = 1000;
const VIEWED: usize = 5000;
/// The part of a file that is searched for the code of a note.
const SOURCE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum Op {
    Add(Place, String),
    Edit(u64, String),
    Remove(Vec<u64>),
    Resolve(Vec<u64>, bool),
    /// The notes with the text that was sent, and the session.
    Sent(Vec<(u64, String)>, String),
    /// A file or a folder has a new name.
    Move(PathBuf, PathBuf),
    /// Mark a file as read at this hash, or take the mark away.
    Viewed(Scope, PathBuf, Option<u64>),
}

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |t| t.as_millis() as u64)
}

fn folder(state: &Path, root: &Path) -> PathBuf {
    let hash = Hash::default()
        .add(root.as_os_str().as_encoded_bytes())
        .finish();
    state.join("notes").join(format!("{hash:016x}"))
}

pub fn read(state: &Path, root: &Path) -> io::Result<Book> {
    let empty = || Book {
        root: root.into(),
        ..Default::default()
    };
    let Some(bytes) = FILE.read(&folder(state, root))? else {
        return Ok(empty());
    };
    let book: Book = serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::other(format!("Cannot read the review notes · {e}")))?;
    if book.root != root {
        return Err(io::Error::other(
            "The review notes belong to another folder",
        ));
    }
    Ok(book)
}

/// Change the notes and return them as saved.
fn change<T>(
    state: &Path,
    root: &Path,
    change: impl FnOnce(&mut Book) -> Result<T, String>,
) -> Result<(Book, T), String> {
    let error = |e: io::Error| e.to_string();
    Directory::private(state).map_err(error)?;
    Directory::private(&state.join("notes")).map_err(error)?;
    let dir = Directory::private(&folder(state, root)).map_err(error)?;
    let dir = dir.lock().map_err(error)?;
    let mut book = read(state, root).map_err(error)?;
    let before = book.clone();
    let result = change(&mut book)?;
    if book != before {
        let bytes = serde_json::to_vec(&book).map_err(|e| e.to_string())?;
        FILE.write(&dir, &bytes).map_err(error)?;
    }
    Ok((book, result))
}

/// Carry out one change. Returns the note it is about, if it is one.
pub fn apply(state: &Path, root: &Path, op: Op) -> Result<(Book, Option<u64>), String> {
    change(state, root, |book| {
        let check = |text: &str| match text.len() {
            _ if text.trim().is_empty() => Err("Write something first".to_owned()),
            n if n > TEXT => Err(format!("A note has at most {} KiB", TEXT / 1024)),
            _ => Ok(()),
        };
        let all = |book: &mut Book, ids: &[u64], each: &dyn Fn(&mut Note)| {
            let notes = book.notes.iter_mut();
            notes.filter(|n| ids.contains(&n.id)).for_each(each);
        };
        match op {
            Op::Add(place, text) => {
                check(&text)?;
                if place.code.len() > CODE {
                    return Err(format!("Select at most {CODE} lines"));
                }
                if book.notes.len() >= NOTES {
                    return Err("Clear old notes first".into());
                }
                book.last += 1;
                book.notes.push(Note {
                    id: book.last,
                    path: place.path,
                    side: place.side,
                    line: place.line,
                    code: place.code,
                    above: place.above,
                    below: place.below,
                    text,
                    created: now(),
                    sent: None,
                    resolved: false,
                    outdated: false,
                    repeated: false,
                });
                return Ok(Some(book.last));
            }
            Op::Edit(id, text) => {
                check(&text)?;
                let note = book.notes.iter_mut().find(|n| n.id == id);
                let note = note.ok_or("The note was deleted meanwhile")?;
                if note.text != text {
                    // The agent has not seen this text.
                    (note.text, note.sent) = (text, None);
                }
                return Ok(Some(id));
            }
            Op::Remove(ids) => book.notes.retain(|n| !ids.contains(&n.id)),
            Op::Resolve(ids, resolved) => all(book, &ids, &|n| n.resolved = resolved),
            Op::Sent(sent, session) => {
                let at = now();
                for (id, text) in sent {
                    // One that was edited meanwhile is still to be sent.
                    let mut notes = book.notes.iter_mut();
                    if let Some(note) = notes.find(|n| n.id == id && n.text == text) {
                        let session = session.clone();
                        note.sent = Some(Sent { at, session });
                    }
                }
            }
            Op::Move(from, to) => {
                let notes = book.notes.iter_mut().filter(|n| n.side == Side::New);
                for path in notes.map(|n| &mut n.path) {
                    if let Some(new) = renamed(path, &from, &to) {
                        *path = new;
                    }
                }
            }
            Op::Viewed(scope, path, hash) => {
                book.viewed.retain(|v| v.path != path || v.scope != scope);
                if let Some(hash) = hash {
                    let extra = (book.viewed.len() + 1).saturating_sub(VIEWED);
                    book.viewed.drain(..extra);
                    book.viewed.push(Viewed { scope, path, hash });
                }
            }
        }
        Ok(None)
    })
}

/// The lines of a file in the form that notes copy them.
pub fn source(root: &Path, path: &Path) -> Option<Vec<String>> {
    load::inside(root, path).ok()?;
    let (bytes, _) = load::content(&root.join(path), SOURCE).ok()?;
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let lines = bytes.split(|&b| b == b'\n').map(|line| {
        let (text, source) = display(line);
        source.unwrap_or(text).into()
    });
    Some(lines.collect())
}

/// Move the notes to where their code is now. A note about removed lines
/// stays as it is, because what it quotes is in the history.
fn follow(book: &mut Book) {
    let mut files: BTreeMap<PathBuf, Vec<&mut Note>> = BTreeMap::new();
    for note in book.notes.iter_mut().filter(|n| n.side == Side::New) {
        files.entry(note.path.clone()).or_default().push(note);
    }
    for (path, notes) in files {
        let lines = source(&book.root, &path);
        let text = lines.as_ref().map(|lines| Text::new(strs(lines)));
        notes.into_iter().for_each(|n| n.follow(text.as_ref()));
    }
}

/// The notes with their current lines.
pub fn current(state: &Path, root: &Path) -> Result<Book, String> {
    let book = read(state, root).map_err(|e| e.to_string())?;
    let mut now = book.clone();
    follow(&mut now);
    if now == book {
        return Ok(book);
    }
    Ok(change(state, root, |book| {
        follow(book);
        Ok(())
    })?
    .0)
}

type Stamp = Option<[i64; 6]>;

/// The state of the files that decide what `current` returns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen(Vec<(PathBuf, Stamp)>);

impl Seen {
    fn new(state: &Path, root: &Path, book: &Book) -> Self {
        let mut paths: Vec<_> = book
            .notes
            .iter()
            .filter(|n| n.side == Side::New)
            .map(|n| root.join(&n.path))
            .collect();
        paths.sort();
        paths.dedup();
        paths.push(folder(state, root).join(FILE.name));
        Self(
            paths
                .into_iter()
                .map(|p| (stamp(&p), p))
                .map(|(s, p)| (p, s))
                .collect(),
        )
    }

    fn current(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|(path, old)| stamp(path) == *old)
    }
}

fn stamp(path: &Path) -> Stamp {
    let m = fs::symlink_metadata(path).ok()?;
    Some([
        m.ino() as i64,
        m.size() as i64,
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ])
}

/// None while nothing changed since `seen`.
pub fn poll(state: &Path, root: &Path, seen: &Seen) -> Option<Result<(Book, Seen), String>> {
    if seen.current() {
        return None;
    }
    Some(look(state, root, || {}))
}

/// The files are looked at before they are read. One that changes in between
/// is then read once more instead of never.
fn look(state: &Path, root: &Path, meanwhile: impl FnOnce()) -> Result<(Book, Seen), String> {
    let mut seen = Seen::new(state, root, &Book::default());
    let book = read(state, root).map_err(|e| e.to_string())?;
    seen.0.extend(Seen::new(state, root, &book).0);
    meanwhile();
    Ok((current(state, root)?, seen))
}

pub type Answer = Result<Option<u64>, String>;
type Order = (PathBuf, PathBuf, Op, mpsc::Sender<Answer>);
type Saved = (PathBuf, Result<Book, String>);

/// Saves away from the input thread, one change after the other.
pub struct Keeper {
    send: mpsc::Sender<Order>,
    saved: mpsc::Receiver<Saved>,
    pub waiting: usize,
}

impl Keeper {
    pub fn start() -> Self {
        let (send, orders) = mpsc::channel::<Order>();
        let (publish, saved) = mpsc::channel();
        thread::spawn(move || {
            for (state, root, op, answer) in orders {
                let (book, result) = match apply(&state, &root, op) {
                    Ok((book, id)) => (Ok(book), Ok(id)),
                    Err(error) => (Err(error.clone()), Err(error)),
                };
                let _ = answer.send(result);
                if publish.send((root, book)).is_err() {
                    break;
                }
            }
        });
        Self {
            send,
            saved,
            waiting: 0,
        }
    }

    pub fn save(&mut self, state: &Path, root: &Path, op: Op) -> mpsc::Receiver<Answer> {
        let (answer, result) = mpsc::channel();
        let order = (state.to_owned(), root.to_owned(), op, answer);
        if self.send.send(order).is_ok() {
            self.waiting += 1;
        }
        result
    }

    pub fn finish(&mut self) {
        while self.waiting > 0 {
            // A disk that does not answer must not hold the window.
            if self.saved.recv_timeout(Duration::from_secs(3)).is_err() {
                return;
            }
            self.waiting -= 1;
        }
    }

    pub fn finished(&mut self) -> Option<Saved> {
        let saved = self.saved.try_recv().ok()?;
        self.waiting -= 1;
        Some(saved)
    }
}

#[cfg(test)]
#[path = "store/tests.rs"]
mod tests;
