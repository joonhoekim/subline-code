//! Bring the index up to date with the records: what grew, what is new and
//! what is gone. The newest records come first, and each part can be searched
//! as soon as it is written.
use super::{
    files::{Roots, Source},
    query::{project, spaced},
    scan::{self, Batch, From, Who},
    store::{self, Store, about, set},
};
use crate::{state_file::Directory, transcript::Kind};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{
    collections::HashMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The text whose words are kept. The oldest conversations give way.
pub const TEXT: u64 = 512 * 1024 * 1024;
const COMMIT: Duration = Duration::from_millis(400);
/// Some agents write a whole conversation again for each message. Erasing
/// takes seconds in a large index, so what they replaced waits this long.
const REPLACED: i64 = 10 * 60 * 1000;

/// How far an update is, for those who wait for it.
#[derive(Debug, Default)]
pub struct Progress {
    pub stop: AtomicBool,
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Grows with each part that can be searched.
    pub parts: AtomicU64,
    /// The update keeps words, or only tokens.
    pub words: AtomicBool,
    running: AtomicBool,
}

impl Progress {
    pub fn start(&self, words: bool) {
        self.stop.store(false, Ordering::Relaxed);
        self.words.store(words, Ordering::Relaxed);
        self.running.store(true, Ordering::Relaxed);
    }

    pub fn end(&self) {
        self.running.store(false, Ordering::Relaxed);
    }

    pub fn runs(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn parts(&self) -> u64 {
        self.parts.load(Ordering::Relaxed)
    }

    pub fn percent(&self) -> Option<u64> {
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed).min(total);
        (total > 0).then(|| done * 100 / total)
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Whether anything changed.
    Done(bool),
    /// Stopped before the end.
    Stopped,
    /// Another window or command does it at the moment.
    Busy,
    /// There is no index any more, and none is made.
    Deleted,
}

/// What the index knows of a record.
struct Known {
    id: i64,
    stamp: u64,
    size: u64,
    indexed: bool,
    from: From,
}

struct Work {
    source: Source,
    from: Option<From>,
}

fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_millis() as i64
}

/// Note that words were deleted, and how long they may stay on the disk.
fn erase_within(db: &Connection, wait: i64) -> rusqlite::Result<()> {
    let old = about(db, "erase")?;
    let by = now() + wait;
    set(db, "erase", if old == 0 { by } else { old.min(by) })
}

fn known(db: &Connection) -> Result<HashMap<PathBuf, Known>> {
    let mut rows =
        db.prepare("SELECT path, id, stamp, size, at, head, state, indexed FROM record")?;
    let mut rows = rows.query([])?;
    let mut all = HashMap::new();
    while let Some(row) = rows.next()? {
        let path: Vec<u8> = row.get(0)?;
        let state: String = row.get(6)?;
        let known = Known {
            id: row.get(1)?,
            stamp: row.get::<_, i64>(2)? as u64,
            size: row.get::<_, i64>(3)? as u64,
            indexed: row.get(7)?,
            from: From {
                at: row.get::<_, i64>(4)? as u64,
                head: row.get::<_, i64>(5)? as u64,
                state: serde_json::from_str(&state).unwrap_or_default(),
            },
        };
        all.insert(PathBuf::from(OsStr::from_bytes(&path)), known);
    }
    Ok(all)
}

pub fn update(
    dir: &Path,
    words: bool,
    roots: &Roots,
    limit: u64,
    progress: &Progress,
) -> Result<Outcome> {
    // Two windows would do the same work.
    let Some(_lock) = Directory::private(dir)?.try_lock()? else {
        return Ok(Outcome::Busy);
    };
    let outcome = Store::with(dir, words, |store| {
        Update {
            store,
            words,
            limit,
            progress,
            ids: HashMap::new(),
        }
        .run(roots)
    });
    progress.total.store(0, Ordering::Relaxed);
    outcome
}

struct Update<'a> {
    store: &'a mut Store,
    words: bool,
    limit: u64,
    progress: &'a Progress,
    ids: HashMap<PathBuf, i64>,
}

impl Update<'_> {
    fn run(&mut self, roots: &Roots) -> Result<Outcome> {
        let (sources, unknown) = roots.list();
        let mut known = known(&self.store.db)?;
        let cutoff = about(&self.store.db, "cutoff")? as u64;
        let mut work = vec![];
        for source in sources {
            let wanted = self.words && source.updated > cutoff;
            let from = match known.remove(&source.path) {
                // Too old for its words before, and not any more.
                Some(old) if wanted && !old.indexed => None,
                Some(old) if old.stamp == source.stamp && old.size == source.size => continue,
                Some(old) => (old.stamp == source.stamp).then_some(old.from),
                None => None,
            };
            work.push(Work { source, from });
        }
        let gone = known
            .into_iter()
            .filter(|(path, _)| !unknown.iter().any(|dir| path.starts_with(dir)));
        let gone: Vec<i64> = gone.map(|(_, k)| k.id).collect();
        self.remove(&gone)?;
        let changed = !gone.is_empty() || !work.is_empty();
        let left = |w: &Work| {
            let done = w.from.as_ref().map_or(0, |f| f.at);
            w.source.size.saturating_sub(done)
        };
        let total = work.iter().map(left).sum();
        self.progress.done.store(0, Ordering::Relaxed);
        self.progress.total.store(total, Ordering::Relaxed);
        self.scan(work)?;
        let stopped = self.progress.stop.load(Ordering::Relaxed);
        let db = &self.store.db;
        // Kept in the index, so an update that ends early leaves it to the next.
        let by = about(db, "erase")?;
        if !stopped && by != 0 && by <= now() && store::erase(db)? {
            set(db, "erase", 0)?;
        }
        Ok(if stopped {
            Outcome::Stopped
        } else {
            Outcome::Done(changed)
        })
    }

    fn remove(&mut self, records: &[i64]) -> Result<()> {
        let change = self.store.db.transaction()?;
        for &id in records {
            forget(&change, id, true)?;
            change.execute("DELETE FROM record WHERE id = ?", [id])?;
        }
        if !records.is_empty() {
            erase_within(&change, 0)?;
        }
        change.commit()?;
        if !records.is_empty() {
            self.progress.parts.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Some threads read and this one writes.
    fn scan(&mut self, work: Vec<Work>) -> Result<()> {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let threads = (cores / 2).clamp(1, 4).min(work.len());
        let next = AtomicUsize::new(0);
        let work: Vec<_> = work
            .into_iter()
            .map(|w| (w.source, Mutex::new(w.from)))
            .collect();
        let stop = &self.progress.stop;
        thread::scope(|scope| {
            let (send, batches) = mpsc::sync_channel::<Batch>(2 * threads);
            for _ in 0..threads {
                let (send, next, work) = (send.clone(), &next, &work);
                scope.spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((source, from)) = work.get(index) else {
                            break;
                        };
                        let from = from.lock().ok().and_then(|mut from| from.take());
                        // A record that cannot be read is tried again later.
                        let mut emit = |batch| send.send(batch).is_ok();
                        let _ = scan::read(source, index, from, stop, &mut emit);
                    }
                });
            }
            drop(send);
            let result = self.write(&work, batches);
            if result.is_err() {
                stop.store(true, Ordering::Relaxed);
            }
            result
        })
    }

    fn write(
        &mut self,
        work: &[(Source, Mutex<Option<From>>)],
        batches: mpsc::Receiver<Batch>,
    ) -> Result<()> {
        let mut batches = batches.into_iter().peekable();
        while batches.peek().is_some() {
            let cutoff = about(&self.store.db, "cutoff")? as u64;
            let started = Instant::now();
            let change = self.store.db.transaction()?;
            for batch in batches.by_ref() {
                let source = &work[batch.source].0;
                let indexed = self.words && source.updated > cutoff;
                let known = self.ids.get(&source.path).copied();
                let id = put(&change, source, &batch, (self.words, indexed), known)?;
                self.ids.insert(source.path.clone(), id);
                if batch.last {
                    self.ids.remove(&source.path);
                }
                self.progress.done.fetch_add(batch.size, Ordering::Relaxed);
                if started.elapsed() > COMMIT {
                    break;
                }
            }
            change.commit()?;
            self.progress.parts.fetch_add(1, Ordering::Relaxed);
            if self.store.is_gone() {
                // Deleted by a command. The next update starts over.
                self.progress.stop.store(true, Ordering::Relaxed);
                return Ok(());
            }
            self.shrink()?;
        }
        Ok(())
    }

    /// Give up the words of the oldest conversations when there are too many.
    fn shrink(&mut self) -> Result<()> {
        let change = self.store.db.transaction()?;
        let sum = "SELECT coalesce(sum(bytes), 0) FROM record";
        let mut bytes: i64 = change.query_row(sum, [], |r| r.get(0))?;
        if bytes as u64 <= self.limit {
            return Ok(());
        }
        let oldest: Vec<(i64, i64, i64)> = change
            .prepare("SELECT id, bytes, updated FROM record WHERE indexed ORDER BY updated, id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, size, updated) in oldest {
            if bytes as u64 <= self.limit / 10 * 9 {
                break;
            }
            forget(&change, id, false)?;
            change.execute(
                "UPDATE record SET indexed = 0, bytes = 0 WHERE id = ?",
                [id],
            )?;
            set(&change, "cutoff", updated)?;
            erase_within(&change, REPLACED)?;
            bytes -= size;
        }
        change.commit()?;
        Ok(())
    }
}

/// Drop what is known of a record, with its tokens or without them. True when
/// it had words.
fn forget(db: &Connection, record: i64, tokens: bool) -> Result<bool> {
    let words = db.execute(
        "DELETE FROM words WHERE rowid IN (SELECT id FROM message WHERE record = ?)",
        [record],
    )?;
    db.execute("DELETE FROM message WHERE record = ?", [record])?;
    if tokens {
        db.execute("DELETE FROM spent WHERE record = ?", [record])?;
    }
    Ok(words > 0)
}

fn put(
    db: &Connection,
    source: &Source,
    batch: &Batch,
    (words, indexed): (bool, bool),
    id: Option<i64>,
) -> Result<i64> {
    let path = source.path.as_os_str().as_bytes();
    let mut state = batch.state.clone();
    // The first words of a conversation are words of it.
    state.title = state.title.filter(|_| words);
    let id = match id {
        Some(id) if !batch.first => id,
        _ => db
            .prepare_cached(
                "INSERT INTO record(path, agent, stamp, size, at, head, state, helper, updated,
                    bytes, indexed) VALUES(?, ?, 0, 0, 0, 0, '', 0, 0, 0, ?)
                ON CONFLICT(path) DO UPDATE SET path = path RETURNING id",
            )?
            .query_row(params![path, source.kind.agent(), indexed], |r| r.get(0))?,
    };
    if batch.first {
        if forget(db, id, true)? {
            let again = matches!(source.kind, Kind::Gemini | Kind::OpenCode);
            erase_within(db, if again { REPLACED } else { 0 })?;
        }
        db.execute(
            "UPDATE record SET bytes = 0, indexed = ? WHERE id = ?",
            params![indexed, id],
        )?;
    }
    let mut bytes = 0;
    if indexed {
        let mut message = db.prepare_cached(
            "INSERT INTO message(record, at, time, who, same) VALUES(?, ?, ?, ?, ?)",
        )?;
        let mut words = db.prepare_cached("INSERT INTO words(rowid, text) VALUES(?, ?)")?;
        for said in &batch.messages {
            let row = message.insert(params![
                id,
                said.at as i64,
                said.time as i64,
                i64::from(said.who == Who::Agent),
                said.same as i64
            ])?;
            words.execute(params![row, spaced(&said.text)])?;
            bytes += said.text.len() as i64;
        }
    }
    let mut spent = db.prepare_cached(
        "INSERT INTO spent VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO UPDATE SET
            input = max(input, excluded.input), cached = max(cached, excluded.cached),
            write = max(write, excluded.write), write_long = max(write_long, excluded.write_long),
            output = max(output, excluded.output), cost = coalesce(excluded.cost, cost)",
    )?;
    for one in &batch.spent {
        let t = &one.tokens;
        spent.execute(params![
            one.key,
            id,
            one.time as i64,
            one.model,
            t.input as i64,
            t.cached as i64,
            t.write as i64,
            t.write_long as i64,
            t.output as i64,
            one.cost
        ])?;
    }
    // A worktree belongs to its project after it was removed, too.
    let folder = state.folder.as_deref().map(Path::new);
    let main = folder.filter(|f| f.is_dir()).map(project);
    let main = main.as_deref().and_then(Path::to_str);
    // Until its last part is here, the next update goes on with the record.
    let size = if batch.last { source.size as i64 } else { -1 };
    db.prepare_cached(
        "UPDATE record SET stamp = ?, size = ?, at = ?, head = ?, state = ?, conversation = ?,
            folder = ?, title = ?, helper = ?, updated = ?, bytes = bytes + ?,
            main = coalesce(?, main) WHERE id = ?",
    )?
    .execute(params![
        source.stamp as i64,
        size,
        batch.at as i64,
        batch.head as i64,
        serde_json::to_string(&state)?,
        state.id,
        state.folder,
        state.title,
        state.helper,
        source.updated as i64,
        bytes,
        main,
        id
    ])?;
    Ok(id)
}
