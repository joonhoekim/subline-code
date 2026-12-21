//! One writer per window. Keep the directory locked across atomic file replacements.
mod snapshot;
#[cfg(test)]
mod tests;

use crate::App;
use snapshot::Layout;
pub(crate) use snapshot::Pending;
use std::{
    ffi::OsStr,
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use subline_terminal_proto as wire;

const LIMIT: u64 = 4 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
pub struct Key(String);

impl Key {
    pub fn resolve(name: Option<&OsStr>, env: Option<&OsStr>) -> io::Result<Option<Self>> {
        if let Some(name) = name.or(env) {
            let Some(name) = name.to_str().filter(|s| {
                (1..=64).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            }) else {
                return Err(io::Error::other(
                    "Expected a layout name of 1–64 ASCII letters, digits, dots, underscores or hyphens, starting with a letter or digit",
                ));
            };
            return Ok(Some(Self(format!("named-{name}"))));
        }
        if wire::remote::host().is_some() {
            return Ok(None);
        }
        Ok(wire::env::own_session()
            .and_then(|id| Self::local(&wire::paths::local_socket_path(), id.0)))
    }

    // A session number alone is reused by fresh daemons. A socket alone is
    // shared by every window. Do not fall back to a global default.
    fn local(socket: &Path, id: u64) -> Option<Self> {
        let meta = socket.symlink_metadata().ok()?;
        (socket.is_absolute() && meta.file_type().is_socket()).then(|| {
            Self(format!(
                "host-{}-{}-{}-{}-{id}",
                meta.dev(),
                meta.ino(),
                meta.ctime(),
                meta.ctime_nsec()
            ))
        })
    }
}

pub struct Store {
    dir: PathBuf,
    lock: File,
    last: Option<Layout>,
    next: Instant,
}

fn private_dir(path: &Path) -> io::Result<File> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let dir = File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(path)?;
    if dir.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "Use a private state directory (mode 0700)",
        ));
    }
    Ok(dir)
}

impl Store {
    pub fn open(key: Key, app: &mut App, preferred: Option<usize>) -> io::Result<Self> {
        let root = crate::tasks::state_dir().map_err(io::Error::other)?;
        Self::open_in(&root, key, app, preferred)
    }

    fn open_in(root: &Path, key: Key, app: &mut App, preferred: Option<usize>) -> io::Result<Self> {
        if !root.is_absolute() {
            return Err(io::Error::other("Expected an absolute state directory"));
        }
        private_dir(root)?;
        let layouts = root.join("layouts");
        private_dir(&layouts)?;
        let dir = layouts.join(key.0);
        let lock = private_dir(&dir)?;
        lock.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => io::Error::other("Layout already open in another window"),
            TryLockError::Error(e) => e,
        })?;
        let last = match File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(dir.join("layout.json"))
        {
            Ok(file) => {
                let metadata = file.metadata()?;
                if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
                    return Err(io::Error::other("Expected a private layout file"));
                }
                let mut bytes = vec![];
                file.take(LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT {
                    return Err(io::Error::other("Layout file too large"));
                }
                let layout: Layout = serde_json::from_slice(&bytes)?;
                layout.restore(app, preferred)?;
                Some(layout)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            dir,
            lock,
            last,
            next: Instant::now() + INTERVAL,
        })
    }

    pub fn due(&self) -> bool {
        Instant::now() >= self.next
    }

    pub fn save(&mut self, app: &mut App) -> io::Result<()> {
        self.next = Instant::now() + INTERVAL;
        app.remember();
        let mut snapshot = Layout::capture(app);
        if let Some(previous) = &self.last {
            snapshot.keep_unavailable(previous);
            if snapshot == *previous {
                return Ok(());
            }
        }
        snapshot.validate()?;
        let bytes = serde_json::to_vec(&snapshot)?;
        if bytes.len() as u64 > LIMIT {
            return Err(io::Error::other("Layout too large to save"));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(self.dir.join("layout.json"))?;
        self.lock.sync_all()?;
        self.last = Some(snapshot);
        Ok(())
    }
}
