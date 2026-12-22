//! Run a program that talks to the network: bounded in time and output, and
//! without a terminal that it could ask questions on.
use crate::Kind;
use std::{
    ffi::OsString,
    io::{self, Read},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// The programs to run. Tests put their own in place.
#[derive(Clone, Debug)]
pub struct Programs {
    pub gh: PathBuf,
    pub glab: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

impl Default for Programs {
    fn default() -> Self {
        Self {
            gh: "gh".into(),
            glab: "glab".into(),
            env: vec![],
        }
    }
}

impl Programs {
    /// `gh` or `glab`, told not to ask, page, colour or look for updates.
    pub fn command(&self, kind: Kind) -> Command {
        let mut command = Command::new(match kind {
            Kind::GitHub => &self.gh,
            Kind::GitLab => &self.glab,
        });
        for (name, value) in [
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_NO_UPDATE_NOTIFIER", "1"),
            ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
            ("GH_SPINNER_DISABLED", "1"),
            ("GH_PAGER", "cat"),
            ("GLAB_NO_PROMPT", "1"),
            ("GLAB_CHECK_UPDATE", "false"),
            ("NO_COLOR", "1"),
        ] {
            command.env(name, value);
        }
        // These would add noise to the output or change its form.
        for name in ["GH_DEBUG", "GH_FORCE_TTY", "CLICOLOR_FORCE", "DEBUG"] {
            command.env_remove(name);
        }
        command.envs(self.env.iter().map(|(k, v)| (k, v)));
        command
    }

    /// The variable whose token replaces the stored login for `host`.
    pub fn token_variable(&self, kind: Kind, host: &str) -> Option<String> {
        let public = host == "github.com" || host.ends_with(".ghe.com");
        let names: &[&str] = match kind {
            Kind::GitHub if public => &["GH_TOKEN", "GITHUB_TOKEN"],
            Kind::GitHub => &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"],
            Kind::GitLab => &["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"],
        };
        let set = |name: &&&str| {
            self.env.iter().any(|(key, _)| key == **name)
                || std::env::var_os(name).is_some_and(|v| !v.is_empty())
        };
        names.iter().find(set).map(|name| (*name).to_owned())
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    pub bytes: u64,
}

pub const REQUEST: Limits = Limits {
    time: Duration::from_secs(40),
    bytes: 16 * 1024 * 1024,
};

#[derive(Debug)]
pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Missing,
    Timeout,
    TooLarge,
    Other(String),
}

/// Stop the program with everything it started, such as `ssh` below `git`.
fn stop(child: &mut Child) {
    // SAFETY: the child leads its own process group and is not reaped yet.
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    let _ = child.wait();
}

pub fn run(command: &mut Command, limits: Limits) -> Result<Output, Failure> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setsid and prctl are async-signal-safe. Without a controlling terminal a
    // password prompt fails at once and cannot draw over the window. The
    // limits below end with this process, so the program has to end too. Git
    // removes its lock files on SIGTERM.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let deadline = Instant::now() + limits.time;
    let mut child = command.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Failure::Missing,
        _ => Failure::Other(e.to_string()),
    })?;
    let (send, parts) = mpsc::channel();
    let streams: [Box<dyn Read + Send>; 2] = [
        Box::new(child.stdout.take().expect("piped")),
        Box::new(child.stderr.take().expect("piped")),
    ];
    for (i, stream) in streams.into_iter().enumerate() {
        let send = send.clone();
        thread::spawn(move || {
            let mut bytes = vec![];
            let result = stream.take(limits.bytes + 1).read_to_end(&mut bytes);
            let _ = send.send((i, result.map(|_| bytes)));
        });
    }
    let mut read = [vec![], vec![]];
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        let failure = match parts.recv_timeout(left) {
            Ok((_, Ok(bytes))) if bytes.len() as u64 > limits.bytes => Failure::TooLarge,
            Ok((i, Ok(bytes))) => {
                read[i] = bytes;
                continue;
            }
            Ok((_, Err(e))) => Failure::Other(e.to_string()),
            Err(_) => Failure::Timeout,
        };
        stop(&mut child);
        return Err(failure);
    }
    // Both streams are closed, so the program is about to end.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                stop(&mut child);
                return Err(Failure::Timeout);
            }
            Err(e) => return Err(Failure::Other(e.to_string())),
        }
    };
    let [stdout, stderr] = read;
    Ok(Output {
        success: status.success(),
        code: status.code(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str, limits: Limits) -> Result<Output, Failure> {
        run(Command::new("sh").args(["-c", script]), limits)
    }

    #[test]
    fn output_and_time_are_bounded_and_no_terminal_is_offered() {
        let output = shell("echo out; echo err >&2; exit 4", REQUEST).unwrap();
        assert_eq!((output.success, output.code), (false, Some(4)));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, "err\n");
        let short = Limits {
            time: Duration::from_millis(200),
            bytes: 1000,
        };
        // The child of the shell holds the pipes, and stops with it.
        assert_eq!(
            shell("sleep 600 & wait", short).err(),
            Some(Failure::Timeout)
        );
        assert_eq!(
            shell(
                "yes",
                Limits {
                    bytes: 1000,
                    ..REQUEST
                }
            )
            .err(),
            Some(Failure::TooLarge)
        );
        assert!(
            !shell("(: < /dev/tty) 2>/dev/null", REQUEST)
                .unwrap()
                .success
        );
        let missing = run(&mut Command::new("/nonexistent/gh"), REQUEST);
        assert_eq!(missing.err(), Some(Failure::Missing));
    }
}
