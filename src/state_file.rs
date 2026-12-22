//! Small files the workbench keeps for itself. The directory is locked, never
//! the file, because each change replaces the file with a new inode.
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// An open directory. A lock on it lasts until the value is dropped.
pub struct Directory {
    path: PathBuf,
    handle: File,
}

fn open(path: &Path) -> io::Result<Directory> {
    let handle = File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(path)?;
    Ok(Directory {
        path: path.to_owned(),
        handle,
    })
}

impl Directory {
    /// A directory only this user can enter, created on first use.
    pub fn private(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::other("Expected an absolute state directory"));
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        let dir = open(path)?;
        if dir.handle.metadata()?.mode() & 0o077 != 0 {
            return Err(io::Error::other(format!(
                "Other users can enter {0}. Run chmod 700 {0}",
                path.display()
            )));
        }
        Ok(dir)
    }

    /// The configuration directory may be readable by others or be a link into
    /// a folder of dotfiles. Files written there are still private.
    pub fn config(path: &Path) -> io::Result<Self> {
        fs::create_dir_all(path)?;
        open(&path.canonicalize()?)
    }

    /// Wait for other windows and commands. Hold this through a read and the
    /// replacement that depends on it.
    pub fn lock(self) -> io::Result<Self> {
        self.handle.lock()?;
        Ok(self)
    }

    /// None when another process holds the directory.
    pub fn try_lock(self) -> io::Result<Option<Self>> {
        match self.handle.try_lock() {
            Ok(()) => Ok(Some(self)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

// Closing the handle would do, except while another thread starts a program:
// its copy of the handle keeps the lock until the program has replaced it.
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = self.handle.unlock();
    }
}

/// One file by name, with the label its messages use.
pub struct StateFile<'a> {
    pub name: &'a str,
    pub label: &'static str,
    pub limit: u64,
}

/// A regular file that nobody else can reach. One without any link was replaced
/// after it was opened, and still has the contents from before.
fn private(file: &fs::Metadata) -> bool {
    file.is_file() && file.mode() & 0o077 == 0 && file.nlink() <= 1
}

impl StateFile<'_> {
    /// Refuse links, special files and files other users can reach. A missing
    /// file or directory is None, and reading creates neither.
    pub fn read(&self, dir: &Path) -> io::Result<Option<Vec<u8>>> {
        let file = match File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(dir.join(self.name))
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let metadata = file.metadata()?;
        if !private(&metadata) {
            return Err(io::Error::other(format!(
                "Expected a private {} file",
                self.label.to_lowercase()
            )));
        }
        let mut bytes = vec![];
        file.take(self.limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > self.limit {
            return Err(io::Error::other(format!("{} file too large", self.label)));
        }
        Ok(Some(bytes))
    }

    /// Replace the file in one step with mode 0600. Readers see the old
    /// contents or the new ones, also after a crash.
    pub fn write(&self, dir: &Directory, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > self.limit {
            return Err(io::Error::other(format!(
                "{} too large to save",
                self.label
            )));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&dir.path)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(dir.path.join(self.name))?;
        dir.handle.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const FILE: StateFile = StateFile {
        name: "example.json",
        label: "Example",
        limit: 16,
    };

    #[test]
    fn reading_during_a_replacement_finds_one_of_the_two() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state");
        let dir = Directory::private(&path).unwrap().lock().unwrap();
        FILE.write(&dir, b"first").unwrap();
        // A reader that opened the file just before keeps one without a name.
        let file = File::open(path.join(FILE.name)).unwrap();
        FILE.write(&dir, b"second").unwrap();
        assert_eq!(file.metadata().unwrap().nlink(), 0);
        assert!(private(&file.metadata().unwrap()));
        let extra = path.join("extra");
        fs::hard_link(path.join(FILE.name), &extra).unwrap();
        assert!(!private(&extra.metadata().unwrap()));
        assert!(FILE.read(&path).is_err());
    }

    #[test]
    fn a_locked_replacement_is_private_and_reading_creates_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state/nested");
        assert_eq!(FILE.read(&path).unwrap(), None);
        assert!(!path.exists());
        let dir = Directory::private(&path).unwrap().lock().unwrap();
        let other = Directory::private(&path).unwrap();
        assert!(other.try_lock().unwrap().is_none());
        FILE.write(&dir, b"first").unwrap();
        FILE.write(&dir, b"second").unwrap();
        let file = path.join(FILE.name);
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(FILE.read(&path).unwrap().unwrap(), b"second");
        assert!(FILE.write(&dir, &[0; 17]).is_err());
        assert_eq!(FILE.read(&path).unwrap().unwrap(), b"second");
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
    }

    #[test]
    fn exposed_linked_and_oversized_files_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE.name);
        let read = || FILE.read(temp.path());
        fs::write(&path, "text").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read().is_ok());
        fs::write(&path, [b'x'; 17]).unwrap();
        assert!(read().is_err());
        fs::remove_file(&path).unwrap();
        symlink("/etc/hostname", &path).unwrap();
        assert!(read().is_err());
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Directory::private(temp.path()).is_err());
        assert!(Directory::private(Path::new("relative")).is_err());
    }
}
