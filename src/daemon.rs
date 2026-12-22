//! Local startup for explicit session creation. The protocol client's connect_or_start
//! can hot restart a running daemon, which the workbench must leave alone.
use crate::{service, sessions::clean};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, TryLockError},
    io,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::Stream;
#[cfg(not(test))]
use subline_terminal_proto::paths;

// Without an absolute state or home directory the protocol's fallback is relative
// to the checkout. Only use a relative socket when the caller explicitly chose it.
fn socket_path(explicit: Option<&OsStr>, path: PathBuf) -> io::Result<PathBuf> {
    if explicit.is_none() && !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Set an absolute XDG_STATE_HOME or HOME for the local session service",
        ));
    }
    Ok(path)
}

/// The socket the caller chose, if any, and the one to use.
#[cfg(not(test))]
fn socket() -> (Option<OsString>, PathBuf) {
    (
        env::var_os("SUBLINE_TERMINAL_SOCKET"),
        paths::local_socket_path(),
    )
}

/// A unit test has no session service. It must never reach the user's.
#[cfg(test)]
fn socket() -> (Option<OsString>, PathBuf) {
    let path = env::temp_dir().join("slc-unit-tests-have-no-daemon/daemon.sock");
    (Some(path.clone().into()), path)
}

/// The file that a running daemon listens on.
pub(crate) fn path() -> io::Result<PathBuf> {
    let (explicit, path) = socket();
    socket_path(explicit.as_deref(), path)
}

pub(crate) fn connect_existing() -> io::Result<Stream> {
    let (explicit, path) = socket();
    Stream::connect(socket_path(explicit.as_deref(), path)?)
}

pub(crate) fn connect_or_start() -> io::Result<Stream> {
    let (explicit, path) = socket();
    let enabled = autostart(
        explicit.as_deref(),
        env::var_os("SLC_NO_AUTOSTART").as_deref(),
    );
    let path = socket_path(explicit.as_deref(), path)?;
    connect(&path, enabled, || Stream::connect(&path), start)
}

fn autostart(socket: Option<&OsStr>, disabled: Option<&OsStr>) -> bool {
    socket.is_none() && disabled != Some(OsStr::new("1"))
}

fn missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// Nothing listens and nothing may be started: a socket of the caller's own,
/// or SLC_NO_AUTOSTART.
fn absent(path: &Path, error: &io::Error) -> io::Error {
    let path = clean(&path.to_string_lossy());
    let said = format!("The session daemon is not running. Start subline-terminald ({path})");
    io::Error::new(error.kind(), said)
}

fn connect<T>(
    path: &Path,
    enabled: bool,
    mut dial: impl FnMut() -> io::Result<T>,
    start: impl FnOnce() -> io::Result<()>,
) -> io::Result<T> {
    match dial() {
        Err(e) if missing(&e) && !enabled => return Err(absent(path, &e)),
        Err(e) if missing(&e) => {}
        result => return result,
    }

    // Serialize concurrent workbench launches until the listener is ready. The daemon
    // itself unlinks a stale socket before binding, so two starters could race.
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing socket directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Startup changes the mode of this directory. Do not follow a symlink to another one.
    let lock = File::options()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(dir)?;
    match lock.try_lock() {
        Ok(()) => {
            match dial() {
                Err(e) if missing(&e) => {}
                result => return result,
            }
            // A regular file can also return ConnectionRefused. Never let startup remove it.
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_socket() => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                _ => return Err(io::Error::other("Daemon socket path is not a socket")),
            }
            start()?;
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match dial() {
            Err(e) if missing(&e) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20))
            }
            Err(e) if missing(&e) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("Waiting for subline-terminald: {e}"),
                ));
            }
            result => return result,
        }
    }
}

fn start() -> io::Result<()> {
    const DAEMON: &str = "subline-terminald";
    let program = env::current_exe()
        .map(|exe| exe.with_file_name(DAEMON))
        .ok()
        .filter(|path| path.is_file())
        .unwrap_or_else(|| DAEMON.into());
    let mut command = service::outside(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and only detaches the child.
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|e| {
        let said = match e.kind() {
            io::ErrorKind::NotFound => {
                format!("{DAEMON} is neither beside slc nor on PATH. Install subline-terminal")
            }
            _ => format!("Could not start {DAEMON}: {e}"),
        };
        io::Error::new(e.kind(), said)
    })?;
    thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied};

    fn unexpected_start() -> io::Result<()> {
        panic!("unexpected start")
    }

    fn fails(kind: io::ErrorKind) -> impl Fn() -> io::Result<()> {
        move || Err(kind.into())
    }

    #[test]
    fn relative_socket_requires_an_explicit_override() {
        let path = PathBuf::from(".local/state/subline-terminal/sock");
        assert_eq!(
            socket_path(None, path.clone()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            socket_path(Some(path.as_os_str()), path.clone()).unwrap(),
            path
        );
        let absolute = PathBuf::from("/home/example/.local/state/subline-terminal/sock");
        assert_eq!(socket_path(None, absolute.clone()).unwrap(), absolute);
    }

    #[test]
    fn symlinked_socket_directory_allows_connection_but_not_startup() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        let path = link.join("sock");
        connect(&path, true, || Ok(()), unexpected_start).unwrap();
        assert!(connect(&path, true, fails(NotFound), unexpected_start).is_err());
    }

    #[test]
    fn custom_socket_or_explicit_opt_out_prevents_startup() {
        assert!(autostart(None, None));
        assert!(autostart(None, Some(OsStr::new("0"))));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing");
        for enabled in [
            autostart(Some(path.as_os_str()), None),
            autostart(Some(OsStr::new("")), None),
            autostart(None, Some(OsStr::new("1"))),
        ] {
            let err = connect(&path, enabled, fails(NotFound), unexpected_start).unwrap_err();
            assert_eq!(err.kind(), NotFound);
            let said = err.to_string();
            assert!(
                said.contains("not running") && said.contains("missing"),
                "{said}"
            );
        }
    }

    #[test]
    fn start_only_for_a_missing_service() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/sock");
        for enabled in [true, false] {
            connect(&path, enabled, || Ok(()), unexpected_start).unwrap();
        }
        let err = connect(&path, true, fails(PermissionDenied), unexpected_start).unwrap_err();
        assert_eq!(err.kind(), PermissionDenied);
        assert!(!path.parent().unwrap().exists());

        let mut started = false;
        let mut attempts = [NotFound, ConnectionRefused, ConnectionRefused].into_iter();
        let dial = || attempts.next().map_or(Ok(()), |kind| Err(kind.into()));
        connect(&path, true, dial, || {
            started = true;
            Ok(())
        })
        .unwrap();
        assert!(started);
    }

    #[test]
    fn another_starter_can_win_the_race() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sock");
        let mut results = [Err(NotFound.into()), Ok(())].into_iter();
        connect(&path, true, || results.next().unwrap(), unexpected_start).unwrap();

        let other = File::open(dir.path()).unwrap();
        other.lock().unwrap();
        let mut results = [Err(NotFound.into()), Err(NotFound.into()), Ok(())].into_iter();
        connect(&path, true, || results.next().unwrap(), unexpected_start).unwrap();
    }

    #[test]
    fn never_replace_a_file_at_the_socket_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sock");
        fs::write(&path, "keep").unwrap();
        assert!(connect(&path, true, fails(ConnectionRefused), unexpected_start).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
    }
}
