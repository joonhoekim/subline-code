//! Explicit local snapshots. Project and worktree paths are opaque Unix paths.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_ITEM: u64 = 8 * 1024 * 1024;
const DEFAULT_QUOTA: u64 = 256 * 1024 * 1024;
fn ours(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no preconditions.
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub project: PathBuf,
    pub worktree: PathBuf,
    pub title: String,
    pub note: String,
    pub kind: String,
    pub revision: Option<String>,
    pub session: Option<String>,
    pub parent: Option<i64>,
    pub sha256: String,
    pub size: u64,
    pub created: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct New<'a> {
    pub project: &'a Path,
    pub worktree: &'a Path,
    pub title: &'a str,
    pub note: &'a str,
    pub kind: &'a str,
    pub revision: Option<&'a str>,
    pub session: Option<&'a str>,
    pub parent: Option<i64>,
}

pub struct Library {
    db: Connection,
    dir: PathBuf,
    quota: u64,
}

const SELECT: &str =
    "SELECT id,project,worktree,title,note,kind,revision,session,parent,sha256,size,created
    FROM artifacts WHERE project=?1";

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        project: OsString::from_vec(row.get(1)?).into(),
        worktree: OsString::from_vec(row.get(2)?).into(),
        title: row.get(3)?,
        note: row.get(4)?,
        kind: row.get(5)?,
        revision: row.get(6)?,
        session: row.get(7)?,
        parent: row.get(8)?,
        sha256: row.get(9)?,
        size: row.get::<_, u32>(10)?.into(),
        created: row.get(11)?,
    })
}

fn lookup(db: &Connection, project: &Path, id: i64) -> Result<Entry> {
    db.query_row(
        &format!("{SELECT} AND id=?2"),
        params![project.as_os_str().as_bytes(), id],
        entry,
    )
    .optional()?
    .with_context(|| format!("no artifact {id} in this project, see slc artifact list"))
}

impl Library {
    pub fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = dir.symlink_metadata()?;
        ensure!(
            meta.is_dir() && ours(&meta),
            "expected a private artifact directory"
        );
        let dir = dir.canonicalize()?;
        let path = dir.join("artifacts.sqlite3");
        // Closing a separate descriptor for an existing SQLite database
        // would release POSIX locks held by other handles in this process.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            result => drop(result?),
        }
        check_private(&path.symlink_metadata()?)?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS artifacts(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project BLOB NOT NULL, worktree BLOB NOT NULL,
                title TEXT NOT NULL, note TEXT NOT NULL, kind TEXT NOT NULL,
                revision TEXT, session TEXT,
                parent INTEGER REFERENCES artifacts(id) ON DELETE SET NULL,
                sha256 TEXT NOT NULL, size INTEGER NOT NULL,
                created INTEGER NOT NULL DEFAULT (unixepoch())
            );
            CREATE INDEX IF NOT EXISTS history ON artifacts(project,id);
            CREATE INDEX IF NOT EXISTS content ON artifacts(sha256,size);
            CREATE TABLE IF NOT EXISTS garbage(sha256 TEXT PRIMARY KEY);",
        )?;
        let mut library = Self {
            db,
            dir,
            quota: DEFAULT_QUOTA,
        };
        library.collect()?;
        Ok(library)
    }

    /// Limit unique content bytes across all projects for saves through this handle.
    pub fn set_quota(&mut self, bytes: u64) {
        self.quota = bytes;
    }

    pub fn save(&mut self, new: New<'_>, bytes: &[u8]) -> Result<Entry> {
        ensure!(bytes.len() as u64 <= MAX_ITEM, "artifact exceeds 8 MiB");
        ensure!(
            matches!(new.kind, "html" | "png" | "text" | "json"),
            "unsupported artifact kind"
        );
        ensure!(!new.title.trim().is_empty(), "missing title");
        ensure!(
            new.title.len() <= 4096 && new.note.len() <= 65536,
            "title or note too long"
        );
        ensure!(
            !new.project.as_os_str().is_empty() && !new.worktree.as_os_str().is_empty(),
            "missing project or worktree"
        );
        let hash = hex::encode(Sha256::digest(bytes));
        // The cleanup record must survive a rollback after publication.
        // A collector can run between these two transactions. Only publish
        // after claiming a record under the same lock as the index change.
        let tx = loop {
            self.db
                .execute("INSERT OR IGNORE INTO garbage VALUES (?1)", [&hash])?;
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.execute("DELETE FROM garbage WHERE sha256=?1", [&hash])? == 1 {
                break tx;
            }
        };
        discard(&staging_path(&self.dir, &hash))?;
        if let Some(id) = new.parent {
            lookup(&tx, new.project, id).context("invalid parent")?;
        }
        let used: i64 = tx.query_row(
            "SELECT coalesce(sum(size),0) FROM
            (SELECT max(size) AS size FROM artifacts WHERE sha256<>?1 GROUP BY sha256)",
            [&hash],
            |r| r.get(0),
        )?;
        ensure!(
            u64::try_from(used)?.saturating_add(bytes.len() as u64) <= self.quota,
            "artifact quota exceeded"
        );
        tx.execute(
            "INSERT INTO artifacts(project,worktree,title,note,kind,revision,session,parent,sha256,size)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                new.project.as_os_str().as_bytes(),
                new.worktree.as_os_str().as_bytes(),
                new.title, new.note, new.kind, new.revision, new.session,
                new.parent, hash, bytes.len() as i64
            ],
        )?;
        let saved = lookup(&tx, new.project, tx.last_insert_rowid())?;
        publish(&self.dir, &saved, bytes)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn list(&self, project: &Path, query: &str, limit: usize) -> Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(&format!(
            "{SELECT} AND
            (instr(lower(title),lower(?2)) OR instr(lower(note),lower(?2)))
            ORDER BY id DESC LIMIT ?3"
        ))?;
        Ok(stmt
            .query_map(
                params![
                    project.as_os_str().as_bytes(),
                    query,
                    i64::try_from(limit).unwrap_or(i64::MAX)
                ],
                entry,
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get(&self, project: &Path, id: i64) -> Result<Entry> {
        lookup(&self.db, project, id)
    }

    pub fn read(&self, project: &Path, id: i64) -> Result<Vec<u8>> {
        // Hold the same lock as collection through the link count check.
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let saved = lookup(&tx, project, id)?;
        let file = open_blob(&blob_path(&self.dir, &saved.sha256)?)?;
        check_private(&file.metadata()?)?;
        tx.commit()?;
        verify(file, &saved)
    }

    pub fn remove(&mut self, project: &Path, id: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved = lookup(&tx, project, id)?;
        tx.execute("DELETE FROM artifacts WHERE id=?1", [id])?;
        tx.execute("INSERT OR IGNORE INTO garbage VALUES (?1)", [saved.sha256])?;
        tx.commit()?;
        self.collect()
            .context("artifact removed, blob cleanup pending")
    }

    // Commit deletion first so a rollback can never restore a dangling entry.
    // A concurrent save may have reused the hash before we reacquire the lock.
    fn collect(&mut self) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut unlinked = false;
        {
            let mut stmt = tx.prepare(
                "SELECT sha256, NOT EXISTS
                    (SELECT 1 FROM artifacts a WHERE a.sha256=g.sha256)
                 FROM garbage g",
            )?;
            for pair in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
            {
                let (hash, unreferenced) = pair?;
                let path = blob_path(&self.dir, &hash)?;
                unlinked |= discard(&staging_path(&self.dir, &hash))?;
                if unreferenced {
                    unlinked |= discard(&path)?;
                }
            }
        }
        if unlinked {
            File::open(&self.dir)?.sync_all()?;
        }
        tx.execute("DELETE FROM garbage", [])?;
        tx.commit()?;
        Ok(())
    }
}

fn check_private(meta: &fs::Metadata) -> Result<()> {
    ensure!(
        meta.is_file() && ours(meta) && meta.nlink() == 1,
        "expected a private regular file"
    );
    Ok(())
}

fn blob_path(dir: &Path, hash: &str) -> Result<PathBuf> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid blob hash"
    );
    Ok(dir.join(format!("artifact-{hash}")))
}

fn staging_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!(".artifact-{hash}"))
}

fn discard(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn open_blob(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

fn verify(file: File, saved: &Entry) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_ITEM + 1).read_to_end(&mut bytes)?;
    ensure!(
        saved.size <= MAX_ITEM
            && saved.size == bytes.len() as u64
            && hex::encode(Sha256::digest(&bytes)) == saved.sha256,
        "artifact integrity check failed"
    );
    Ok(bytes)
}

fn publish(dir: &Path, saved: &Entry, bytes: &[u8]) -> Result<()> {
    let path = blob_path(dir, &saved.sha256)?;
    match open_blob(&path) {
        Ok(file) => {
            check_private(&file.metadata()?)?;
            return verify(file, saved).map(drop);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let temp = staging_path(dir, &saved.sha256);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::hard_link(&temp, &path)
    })();
    fs::remove_file(temp)?;
    result?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn new(project: &Path) -> New<'_> {
        New {
            project,
            worktree: Path::new("/tree"),
            title: "Preview",
            note: "one\n100% done",
            kind: "text",
            revision: Some("abc"),
            session: Some("s1"),
            parent: None,
        }
    }

    #[test]
    fn history_is_scoped_and_survives_reopening() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let mut lib = Library::open(&dir)?;
        let a = Path::new("/a");
        let b = Path::new("/b");
        let first = lib.save(new(a), b"abc")?;
        let child = New {
            parent: Some(first.id),
            ..new(a)
        };
        assert!(
            lib.save(
                New {
                    project: b,
                    ..child
                },
                b"x"
            )
            .is_err()
        );
        assert!(lib.get(b, first.id).is_err());
        assert!(lib.read(b, first.id).is_err());
        assert!(lib.remove(b, first.id).is_err());
        assert!(lib.list(b, "", 10)?.is_empty());
        let second = lib.save(child, b"def")?;
        drop(lib);
        let mut lib = Library::open(&dir)?;
        assert_eq!(lib.list(a, "PREVIEW", 1)?[0].id, second.id);
        assert_eq!(lib.list(a, "100%", 10)?.len(), 2);
        assert!(lib.list(a, "_", 10)?.is_empty());
        let saved = lib.get(a, second.id)?;
        assert_eq!(saved.parent, Some(first.id));
        assert_eq!(saved.session.as_deref(), Some("s1"));
        assert_eq!(saved.revision.as_deref(), Some("abc"));
        assert_eq!(saved.note, child.note);
        assert!(saved.created > 0);
        lib.remove(a, first.id)?;
        assert_eq!(lib.get(a, second.id)?.parent, None);
        assert_eq!(lib.read(a, second.id)?, b"def");
        Ok(())
    }

    #[test]
    fn quota_counts_shared_bytes_until_last_delete() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let mut lib = Library::open(&dir)?;
        let a = Path::new("/a");
        let b = Path::new("/b");
        assert!(lib.save(new(a), &vec![0; MAX_ITEM as usize + 1]).is_err());
        assert!(
            lib.save(
                New {
                    kind: "pdf",
                    ..new(a)
                },
                b""
            )
            .is_err()
        );
        lib.set_quota(3);
        let one = lib.save(new(a), b"abc")?;
        let two = lib.save(new(b), b"abc")?;
        let path = blob_path(&dir, &one.sha256)?;
        assert_eq!(fs::read(&path)?, b"abc");
        for p in [&dir, &path, &dir.join("artifacts.sqlite3")] {
            assert_eq!(p.metadata()?.mode() & 0o077, 0);
        }
        lib.remove(a, one.id)?;
        assert!(lib.save(new(a), b"x").is_err());
        assert_eq!(lib.read(b, two.id)?, b"abc");
        lib.remove(b, two.id)?;
        assert!(!path.exists());
        assert!(lib.save(new(a), b"xyz")?.id > two.id);
        Ok(())
    }

    #[test]
    fn rejects_corruption_and_symlinks_even_with_matching_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let mut lib = Library::open(&dir)?;
        let a = Path::new("/a");
        let one = lib.save(new(a), b"abc")?;
        let path = blob_path(&dir, &one.sha256)?;
        let target = root.path().join("target");
        fs::write(&path, b"bad")?;
        assert!(lib.read(a, one.id).is_err());
        assert!(lib.save(new(a), b"abc").is_err());
        fs::write(&path, b"abc")?;
        fs::rename(&path, &target)?;
        symlink(&target, &path)?;
        assert!(lib.read(a, one.id).is_err());
        assert!(lib.save(new(a), b"abc").is_err());
        assert_eq!(lib.list(a, "", 10)?.len(), 1);
        lib.remove(a, one.id)?;
        assert_eq!(fs::read(target)?, b"abc");
        Ok(())
    }

    #[test]
    fn reopening_retries_cleanup_and_preserves_reused_content() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let mut lib = Library::open(&dir)?;
        let project = Path::new("/a");
        let old = lib.save(new(project), b"old")?;
        let reused = lib.save(new(project), b"reused")?;
        // Simulate a stop after committing the deletions but before collection.
        lib.db.execute_batch(
            "BEGIN IMMEDIATE;
             INSERT INTO garbage SELECT sha256 FROM artifacts;
             DELETE FROM artifacts;
             COMMIT;",
        )?;
        let replacement = lib.save(new(project), b"reused")?;
        assert_ne!(replacement.id, reused.id);
        drop(lib);
        let lib = Library::open(&dir)?;
        assert!(!blob_path(&dir, &old.sha256)?.exists());
        assert_eq!(lib.read(project, replacement.id)?, b"reused");
        Ok(())
    }

    #[test]
    fn interrupted_publication_recovers_partial_and_linked_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let project = Path::new("/a");
        let mut lib = Library::open(&dir)?;
        let saved = lib.save(new(project), b"keep")?;
        let orphan = hex::encode(Sha256::digest(b"orphan"));
        let partial = hex::encode(Sha256::digest(b"partial"));
        for hash in [&partial, &orphan, &saved.sha256] {
            lib.db.execute("INSERT INTO garbage VALUES (?1)", [hash])?;
        }
        fs::write(staging_path(&dir, &partial), b"part")?;
        fs::write(staging_path(&dir, &orphan), b"orphan")?;
        fs::hard_link(staging_path(&dir, &orphan), blob_path(&dir, &orphan)?)?;
        drop(lib);
        let lib = Library::open(&dir)?;
        assert!(!staging_path(&dir, &partial).exists());
        assert!(!staging_path(&dir, &orphan).exists());
        assert!(!blob_path(&dir, &orphan)?.exists());
        assert_eq!(lib.read(project, saved.id)?, b"keep");
        Ok(())
    }

    #[test]
    fn concurrent_handles_cannot_overbook_quota() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("library");
        let barrier = std::sync::Barrier::new(2);
        let project = Path::new("/a");
        std::thread::scope(|scope| {
            let save = |byte| {
                barrier.wait();
                let mut lib = Library::open(&dir).unwrap();
                lib.set_quota(1);
                lib.save(new(project), &[byte])
            };
            let first = scope.spawn(move || save(1));
            let second = save(2);
            let first = first.join().unwrap();
            assert_ne!(first.is_ok(), second.is_ok());
            assert!(first.and(second).unwrap_err().to_string().contains("quota"));
        });
        assert_eq!(Library::open(&dir)?.list(project, "", 10)?.len(), 1);
        Ok(())
    }
}
