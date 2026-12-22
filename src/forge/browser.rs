//! Open a page in the user's browser. The window goes on meanwhile, and says
//! so when the opener fails.
use crate::{
    App,
    background::{Job, Pace},
};
use std::{
    collections::VecDeque,
    io,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// Some openers stay until the browser closes. One that fails does so soon.
const SOON: Duration = Duration::from_secs(5);

/// The addresses that still have to be opened, the oldest first.
#[derive(Default)]
pub struct Browser(VecDeque<String>);

impl Browser {
    /// The address comes from the service, so only a web address gets further.
    pub fn open(&mut self, address: &str) -> Result<(), String> {
        if subline_forge::text::address(address).is_empty() {
            return Err("No web address to open".into());
        }
        self.0.push_back(address.to_owned());
        Ok(())
    }
}

pub struct OpenJob(String);

impl Job for OpenJob {
    type Reply = Result<(), String>;
    const PACE: Pace = Pace::fixed(Duration::from_millis(20));

    fn visible(app: &App) -> Option<Self> {
        app.forge.browser.0.front().cloned().map(Self)
    }

    fn read(self) -> Self::Reply {
        start(OPENER, &self.0, SOON)
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.forge.browser.0.pop_front();
        let failed = reply.is_err();
        if let Err(error) = reply {
            app.error = Some(error);
        }
        failed
    }
}

/// An error when the opener ends with one within `soon`.
fn start(opener: &str, address: &str, soon: Duration) -> Result<(), String> {
    let mut command = Command::new(opener);
    command
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe. Without a desktop the opener looks
    // for a browser in the terminal, which would draw over the window.
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start {opener} · {e}"))?;
    let (send, ended) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(child.wait());
    });
    match ended.recv_timeout(soon) {
        Ok(Ok(status)) if !status.success() => Err(format!("{opener} cannot open {address}")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn a_failing_opener_is_reported_and_has_no_terminal() {
        let temp = tempfile::tempdir().unwrap();
        let opener = temp.path().join("opener");
        let seen = temp.path().join("seen");
        let run = |script: &str, soon| {
            fs::write(&opener, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&opener, fs::Permissions::from_mode(0o755)).unwrap();
            start(opener.to_str().unwrap(), "https://example.org/a", soon)
        };
        let far = Duration::from_secs(60);
        let error = run("exit 3", far).unwrap_err();
        assert!(error.contains("https://example.org/a"), "{error}");
        let script = format!(
            "(: < /dev/tty) 2>/dev/null && exit 1; echo \"$1\" > '{}'",
            seen.display()
        );
        run(&script, far).unwrap();
        assert_eq!(
            fs::read_to_string(&seen).unwrap(),
            "https://example.org/a\n"
        );
        // One that stays open is not waited for.
        run("exec sleep 5", Duration::ZERO).unwrap();
        assert!(start("/nonexistent/opener", "https://a.org", far).is_err());
    }

    #[test]
    fn only_web_addresses_wait_and_an_error_reaches_the_window() {
        let mut app = App::new(vec![]).unwrap();
        for bad in ["", "file:///etc/passwd", "javascript:alert(1)", "--help"] {
            assert!(app.forge.browser.open(bad).is_err(), "{bad}");
        }
        assert!(OpenJob::visible(&app).is_none());
        app.forge.browser.open("https://example.org").unwrap();
        assert!(OpenJob::visible(&app).is_some());
        assert!(OpenJob::apply(Err("failed".into()), &mut app));
        assert_eq!(app.error.as_deref(), Some("failed"));
        assert!(OpenJob::visible(&app).is_none());
    }
}
