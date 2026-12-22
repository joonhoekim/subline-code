//! The index in a private folder. It keeps the words of the conversations with
//! the places where the records have them, and no text to read. It can be
//! deleted at any time and is built again from the records.
use crate::state_file::Directory;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: i64 = 1;
const NAME: &str = "index.db";
/// SQLite stops here whatever the records hold, in pages of 4 KB.
const PAGES: u32 = 2 * 1024 * 1024 / 4;

const TABLES: &str = "
CREATE TABLE record(
    id INTEGER PRIMARY KEY, path BLOB NOT NULL UNIQUE, agent TEXT NOT NULL,
    stamp INT NOT NULL, size INT NOT NULL, at INT NOT NULL, head INT NOT NULL,
    state TEXT NOT NULL, conversation TEXT, folder TEXT, title TEXT, helper INT NOT NULL,
    updated INT NOT NULL, bytes INT NOT NULL, indexed INT NOT NULL, main TEXT);
CREATE TABLE message(
    id INTEGER PRIMARY KEY, record INT NOT NULL, at INT NOT NULL, time INT NOT NULL,
    who INT NOT NULL, same INT NOT NULL);
CREATE INDEX message_record ON message(record);
CREATE TABLE spent(
    key BLOB NOT NULL, record INT NOT NULL, time INT NOT NULL, model TEXT NOT NULL,
    input INT NOT NULL, cached INT NOT NULL, write INT NOT NULL, write_long INT NOT NULL,
    output INT NOT NULL, cost REAL, PRIMARY KEY(key, record)) WITHOUT ROWID;
CREATE INDEX spent_record ON spent(record);
CREATE TABLE about(name TEXT PRIMARY KEY, value INT NOT NULL) WITHOUT ROWID;
CREATE VIRTUAL TABLE words USING fts5(text, content='', contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2');
";

pub struct Store {
    pub db: Connection,
    file: PathBuf,
    identity: (u64, u64),
}

fn identity(path: &Path) -> io::Result<(u64, u64)> {
    let meta = path.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

fn damaged(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<rusqlite::Error>();
    matches!(
        error.and_then(rusqlite::Error::sqlite_error_code),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

impl Store {
    /// Open the index, or start a new one. One from another version, a damaged
    /// one and one that keeps words when it should not are replaced.
    pub fn open(dir: &Path, words: bool) -> Result<Self> {
        Directory::private(dir)?;
        match Self::connect(dir, words) {
            Ok(Some(store)) => Ok(store),
            Err(e) if !damaged(&e) => Err(e),
            _ => {
                clear(dir)?;
                Self::connect(dir, words)?.context("Cannot create the index of conversations")
            }
        }
    }

    /// None when it is of another kind.
    fn connect(dir: &Path, words: bool) -> Result<Option<Self>> {
        let file = dir.join(NAME);
        // SQLite gives its other files the mode of this one.
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(&file)?;
        let mut db = Connection::open(&file)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "max_page_count", PAGES)?;
        // Deleted words are overwritten, not only marked as free room.
        db.pragma_update(None, "secure_delete", true)?;
        let version = |db: &Connection| -> rusqlite::Result<i64> {
            db.pragma_query_value(None, "user_version", |r| r.get(0))
        };
        // Only a new index is written to: an update can hold the lock for long.
        if version(&db)? == 0 {
            let change = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if version(&change)? == 0 {
                change.execute_batch(TABLES)?;
                change.pragma_update(None, "user_version", VERSION)?;
                set(&change, "words", words.into())?;
            }
            change.commit()?;
        }
        if version(&db)? != VERSION || about(&db, "words")? != i64::from(words) {
            return Ok(None);
        }
        let identity = identity(&file)?;
        Ok(Some(Self { db, file, identity }))
    }

    /// Whether someone deleted the index while it was open here.
    pub fn is_gone(&self) -> bool {
        identity(&self.file).ok() != Some(self.identity)
    }

    /// Run something again with a new index when the old one is damaged.
    pub fn with<T>(dir: &Path, words: bool, act: impl Fn(&mut Self) -> Result<T>) -> Result<T> {
        let once = || act(&mut Self::open(dir, words)?);
        match once() {
            Err(e) if damaged(&e) => {
                clear(dir)?;
                once()
            }
            result => result,
        }
    }
}

/// The words of deleted messages stay in the index until its parts are merged,
/// and in the journal until that is written back. False when a reader is in
/// the way.
pub fn erase(db: &Connection) -> rusqlite::Result<bool> {
    db.execute("INSERT INTO words(words) VALUES('optimize')", [])?;
    let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    Ok(busy == 0)
}

pub fn about(db: &Connection, name: &str) -> rusqlite::Result<i64> {
    let query = "SELECT value FROM about WHERE name = ?";
    let value = db.query_row(query, [name], |r| r.get(0)).optional()?;
    Ok(value.unwrap_or(0))
}

pub fn set(db: &Connection, name: &str, value: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO about VALUES(?1, ?2) ON CONFLICT DO UPDATE SET value = ?2",
        params![name, value],
    )?;
    Ok(())
}

/// Delete the index and return the bytes it took. A window that searches
/// notices it and starts over.
pub fn clear(dir: &Path) -> Result<u64> {
    ensure!(dir.is_absolute(), "Expected an absolute state directory");
    let mut freed = 0;
    for name in [NAME, "index.db-wal", "index.db-shm"] {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Ok(meta) => freed += meta.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(freed)
}

pub fn exists(dir: &Path) -> bool {
    dir.join(NAME).exists()
}

/// Whether there is an index that keeps words.
pub fn has_words(dir: &Path) -> bool {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let read = || {
        let db = Connection::open_with_flags(dir.join(NAME), flags)?;
        db.busy_timeout(Duration::from_secs(5))?;
        about(&db, "words")
    };
    // One that cannot be read may have some.
    exists(dir) && !matches!(read(), Ok(0))
}
