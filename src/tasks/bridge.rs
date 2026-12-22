//! Some launchers filter shell environments. A per-run socket supplies a
//! worker binding only to processes descended from this launch supervisor.
use super::Binding;
use anyhow::{Context, Result, ensure};
use nix::sys::socket::{getsockopt, sockopt};
use std::{
    env,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

pub(super) struct Bridge {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
}

#[cfg(target_os = "linux")]
fn parent(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(target_os = "macos")]
fn parent(pid: i32) -> Option<i32> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "ppid="])
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn belongs_to_supervisor(stream: &UnixStream) -> Result<bool> {
    #[cfg(target_os = "linux")]
    let mut pid = getsockopt(stream, sockopt::PeerCredentials)?.pid();
    #[cfg(target_os = "macos")]
    let mut pid = getsockopt(stream, sockopt::LocalPeerPid)?;
    for _ in 0..64 {
        if pid <= 1 {
            return Ok(false);
        }
        if pid as u32 == std::process::id() {
            return Ok(true);
        }
        let Some(next) = parent(pid) else {
            return Ok(false);
        };
        pid = next;
    }
    Ok(false)
}

impl Bridge {
    pub fn start(dir: &Path, run: i64, session: &str, token: &str) -> Result<Self> {
        // A fixed short parent keeps the socket path within the macOS limit.
        let tmp = tempfile::Builder::new()
            .prefix("sc-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let path = tmp.path().join("run");
        let listener = UnixListener::bind(&path)?;
        let daemon = subline_terminal_proto::paths::local_socket_path();
        let bytes = serde_json::to_vec(&(
            dir,
            run,
            session,
            token,
            daemon,
            crate::launch::local_only(),
        ))?;
        thread::Builder::new()
            .name("worker-context".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    if belongs_to_supervisor(&stream).unwrap_or(false) {
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let _ = stream.write_all(&bytes);
                    }
                }
            })?;
        Ok(Self { _dir: tmp, path })
    }
}

pub(crate) fn connect(path: &str) -> Result<(PathBuf, Binding)> {
    let stream = UnixStream::connect(path).context("worker supervisor unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut bytes = Vec::new();
    stream.take(16384).read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty(),
        "command outside the assigned worker process tree"
    );
    // Older supervisors send the first five fields only.
    #[derive(serde::Deserialize)]
    struct ContextFields(
        PathBuf,
        i64,
        String,
        String,
        PathBuf,
        #[serde(default)] bool,
    );
    let ContextFields(dir, run, session, token, daemon, local_only) =
        serde_json::from_slice(&bytes)?;
    Ok((
        dir,
        Binding {
            run,
            session,
            token,
            daemon,
            local_only: local_only || crate::launch::local_only(),
        },
    ))
}

pub(crate) fn prefix(path: &Path) -> Result<String> {
    let exe = env::current_exe()?;
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\"'\"'"));
    Ok(format!("{} --via {}", quote(&exe), quote(path)))
}
