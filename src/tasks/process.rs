//! The supervisor holds the lock while observing the direct member process.
//! Losing the lock alone says nothing about whether the member exited.
use anyhow::{Result, ensure};
use std::{
    fs::{File, TryLockError},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const EXITED: &[u8] = b"exited\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Observing,
    Exited,
    Unknown,
}

fn path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("run-{key}.process"))
}

fn open(dir: &Path, key: &str, create: bool) -> Result<File> {
    // std opens files close-on-exec, so the member cannot keep this lock alive.
    let file = File::options()
        .read(true)
        .write(create)
        .create(create)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path(dir, key))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0,
        "expected a private process file for run {key}"
    );
    Ok(file)
}

pub(super) struct Monitor(File);

impl Drop for Monitor {
    fn drop(&mut self) {
        // A concurrent fork can hold a duplicate until exec closes it.
        let _ = self.0.unlock();
    }
}

impl Monitor {
    pub(super) fn begin(dir: &Path, key: &str) -> Result<Self> {
        let file = open(dir, key, true)?;
        file.try_lock()?;
        // Only the registration that owns the lock can reset the marker.
        file.set_len(0)?;
        Ok(Self(file))
    }

    pub(super) fn exited(mut self) -> Result<()> {
        self.0.write_all(EXITED)?;
        Ok(())
    }
}

pub(crate) fn status(dir: &Path, key: &str) -> Status {
    let Ok(file) = open(dir, key, false) else {
        return Status::Unknown;
    };
    // Concurrent readers must not look like a supervisor to each other.
    match file.try_lock_shared() {
        Err(TryLockError::WouldBlock) => Status::Observing,
        Err(TryLockError::Error(_)) => Status::Unknown,
        Ok(()) => {
            let mut marker = Vec::new();
            let mut reader = (&file).take(EXITED.len() as u64 + 1);
            let read = reader.read_to_end(&mut marker);
            if file.unlock().is_ok() && read.is_ok() && marker == EXITED {
                Status::Exited
            } else {
                Status::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::symlink,
        process::{Command, Stdio},
    };

    #[test]
    fn only_explicit_exit_survives_the_monitor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        let monitor = Monitor::begin(dir, "1")?;
        assert_eq!(fs::metadata(path(dir, "1"))?.mode() & 0o777, 0o600);
        assert_eq!(status(dir, "1"), Status::Observing);
        assert_eq!(status(dir, "2"), Status::Unknown);
        assert!(Monitor::begin(dir, "1").is_err());
        monitor.exited()?;
        assert_eq!(status(dir, "1"), Status::Exited);

        let replacement = Monitor::begin(dir, "1")?;
        assert_eq!(status(dir, "1"), Status::Observing);
        drop(replacement);
        assert_eq!(status(dir, "1"), Status::Unknown);
        Ok(())
    }

    #[test]
    fn reads_leave_missing_and_invalid_evidence_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path();
        assert_eq!(status(dir, "1"), Status::Unknown);
        assert_eq!(fs::read_dir(dir)?.count(), 0);
        Monitor::begin(dir, "1")?.exited()?;
        symlink(path(dir, "1"), path(dir, "2"))?;
        assert_eq!(status(dir, "2"), Status::Unknown);
        assert!(Monitor::begin(dir, "2").is_err());
        let reader = File::open(path(dir, "1"))?;
        reader.try_lock_shared()?;
        assert_eq!(status(dir, "1"), Status::Exited);
        drop(reader);
        fs::write(path(dir, "1"), b"exited\nextra")?;
        assert_eq!(status(dir, "1"), Status::Unknown);
        assert_eq!(fs::read(path(dir, "1"))?, b"exited\nextra");
        Ok(())
    }

    #[test]
    fn child_does_not_inherit_the_supervisor_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let monitor = Monitor::begin(dir.path(), "1")?;
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn()?;
        drop(monitor);
        let observed = status(dir.path(), "1");
        assert!(child.wait()?.success());
        assert_eq!(observed, Status::Unknown);
        Ok(())
    }
}
