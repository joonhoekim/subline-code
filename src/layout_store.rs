//! One writer per window. Keep the directory locked across atomic file replacements.
mod snapshot;
pub use snapshot::Place;
#[cfg(test)]
mod tests;

use crate::{
    App,
    state_file::{Directory, StateFile},
};
use snapshot::Layout;
pub(crate) use snapshot::Pending;
use std::{
    ffi::OsStr,
    io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    time::{Duration, Instant},
};
use subline_terminal_proto as wire;

const FILE: StateFile = StateFile {
    name: "layout.json",
    label: "Layout",
    limit: 4 * 1024 * 1024,
};
const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
pub struct Key(String);

impl Key {
    /// The name the user gave, if they did.
    pub fn name(&self) -> Option<&str> {
        self.0.strip_prefix("named-")
    }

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
    // Locked for as long as the window owns this layout.
    dir: Directory,
    last: Option<Layout>,
    next: Instant,
}

impl Store {
    pub fn open(key: Key, app: &mut App, preferred: Option<usize>) -> io::Result<Self> {
        let root = crate::tasks::state_dir().map_err(io::Error::other)?;
        Self::open_in(&root, key, app, preferred)
    }

    fn open_in(root: &Path, key: Key, app: &mut App, preferred: Option<usize>) -> io::Result<Self> {
        Directory::private(root)?;
        let layouts = root.join("layouts");
        Directory::private(&layouts)?;
        let dir = Directory::private(&layouts.join(key.0))?
            .try_lock()?
            .ok_or_else(|| io::Error::other("Layout already open in another window"))?;
        let last = match FILE.read(dir.path())? {
            Some(bytes) => {
                let layout: Layout = serde_json::from_slice(&bytes)?;
                layout.restore(app, preferred)?;
                Some(layout)
            }
            None => None,
        };
        Ok(Self {
            dir,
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
        FILE.write(&self.dir, &serde_json::to_vec(&snapshot)?)?;
        self.last = Some(snapshot);
        Ok(())
    }
}
