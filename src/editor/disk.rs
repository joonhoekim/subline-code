//! The file behind the editor: reading it, watching it and writing it.
use std::{
    fs::{File, Metadata, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

pub const LIMIT: u64 = 512 * 1024;
const PACE: Duration = Duration::from_secs(1);

pub fn read(path: &Path) -> io::Result<(String, Metadata)> {
    if path.canonicalize()? != path || !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("File path changed"));
    }
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::other("Use an external editor for linked files"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other(
            "Use an external editor for files over 512 KiB",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| io::Error::other("Expected UTF-8 text"))?;
    Ok((text, meta))
}

/// What the file holds, or None once it is gone.
pub type Content = Option<String>;

pub fn content(path: &Path) -> io::Result<Content> {
    match read(path) {
        Ok((text, _)) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub enum Saved {
    Done,
    /// The file is not what the editor last saw, and is untouched.
    Changed(Content),
}

/// Write the text if the file still is what the editor last saw. A file that
/// was deleted is made again, with the permissions it had.
pub fn save(
    path: &Path,
    seen: &Content,
    permissions: &Permissions,
    text: &str,
) -> io::Result<Saved> {
    if text.len() as u64 > LIMIT {
        return Err(io::Error::other(
            "File exceeds the built-in editor limit of 512 KiB",
        ));
    }
    let folder = path.parent().unwrap();
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(text.as_bytes())?;
    if seen.is_none() {
        temp.as_file().set_permissions(permissions.clone())?;
        temp.as_file().sync_all()?;
        return match temp.persist_noclobber(path) {
            Ok(_) => Ok(Saved::Done),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                Ok(Saved::Changed(content(path)?))
            }
            Err(e) => Err(e.error),
        };
    }
    let (current, meta) = match read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Saved::Changed(None)),
        found => found?,
    };
    if Some(&current) != seen.as_ref() {
        return Ok(Saved::Changed(Some(current)));
    }
    let replacement = temp.as_file().metadata()?;
    if meta.mode() & 0o6200 != 0o200
        || replacement.uid() != meta.uid()
        || replacement.gid() != meta.gid()
    {
        return Err(io::Error::other(
            "Use an external editor for protected files",
        ));
    }
    temp.as_file().set_permissions(meta.permissions())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(Saved::Done)
}

/// Looks at the file once a second until it is dropped, and reads it only when
/// something about it changed.
pub struct Watch {
    news: Receiver<Result<Content, String>>,
    _stop: Sender<()>,
}

impl Watch {
    pub fn start(path: PathBuf, pace: Duration) -> Self {
        let (send, news) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        thread::spawn(move || {
            let look = || {
                let meta = path.symlink_metadata().ok()?;
                let time = (
                    meta.mtime(),
                    meta.mtime_nsec(),
                    meta.ctime(),
                    meta.ctime_nsec(),
                );
                Some((time, meta.len(), meta.ino()))
            };
            // The first look also finds what happened since the file was read.
            let mut seen = None;
            while stopped.recv_timeout(pace) == Err(RecvTimeoutError::Timeout) {
                let now = Some(look());
                if now == seen {
                    continue;
                }
                seen = now;
                if send
                    .send(content(&path).map_err(|e| e.to_string()))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self { news, _stop: stop }
    }

    pub fn of(path: &Path) -> Self {
        Self::start(path.into(), PACE)
    }

    /// The last state of the file, if there is news.
    pub fn news(&self) -> Option<Result<Content, String>> {
        self.news.try_iter().last()
    }
}
