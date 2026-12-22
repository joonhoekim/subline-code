//! A command of slc that the user's service manager runs: a systemd user unit
//! on Linux and a launchd agent on macOS. Nothing is installed unless the user
//! asks for it.
use crate::config_dir;
use std::{
    env,
    ffi::OsStr,
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

/// Which command runs, and how.
pub struct Job {
    /// The first word of its command and the end of its unit's name.
    pub name: &'static str,
    pub word: &'static str,
    pub about: &'static str,
    /// The same in a terminal, for a machine without the service manager.
    pub instead: &'static str,
    /// What a systemd timer every minute is for. Without one the command
    /// stays, and starts again when it fails.
    pub timer: Option<&'static str>,
}

/// Tells a start of the session daemon that a systemd service asks for it.
const INSIDE: &str = "SLC_AUTO_SERVICE";
/// About the service itself. Programs in a session must not believe that they
/// are the service.
pub const VARS: [&str; 7] = [
    INSIDE,
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "SYSTEMD_EXEC_PID",
    "MANAGERPID",
    "MANAGERPIDFDID",
    "NOTIFY_SOCKET",
];
/// What the command needs of the environment of the user's shell.
const KEPT: [&str; 11] = [
    "SHELL",
    "LANG",
    "LC_ALL",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "SUBLINE_CODE_STATE_DIR",
    "SUBLINE_TERMINAL_SOCKET",
    "SLC_NO_AUTOSTART",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Manager {
    Systemd,
    Launchd,
}

const HERE: Manager = if cfg!(target_os = "macos") {
    Manager::Launchd
} else {
    Manager::Systemd
};

/// Runs a command of the service manager.
type Call<'a> = &'a dyn Fn(&[&str]) -> Result<(), String>;

pub struct Service {
    job: &'static Job,
    manager: Manager,
    /// Where the files go.
    folder: PathBuf,
    user: u32,
}

/// The daemon outlives the service that starts it, so it gets a place of its
/// own beside the service.
pub fn outside(program: PathBuf) -> Command {
    let inside = env::var_os(INSIDE).is_some_and(|v| v == "systemd");
    let mut command = if inside && find("systemd-run").is_some() {
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--quiet", "--collect", "--"])
            .arg(program);
        command
    } else {
        Command::new(program)
    };
    for name in VARS {
        command.env_remove(name);
    }
    command
}

fn find(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let mut files = env::split_paths(&path).map(|dir| dir.join(name));
    files.find(|file| file.is_absolute() && file.is_file())
}

/// A garbage collection may take such a path away once slc is updated.
fn fleeting(path: &Path) -> bool {
    path.starts_with("/nix/store")
}

/// A path that will still name slc after an update.
fn program(exe: &Path, path: &OsStr) -> Result<PathBuf, String> {
    let found = env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !fleeting(dir))
        .flat_map(|dir| [dir.join("slc"), dir.join("subline-code")])
        .find(|file| file.canonicalize().is_ok_and(|file| file == exe));
    match found {
        Some(file) => Ok(file),
        None if !fleeting(exe) => Ok(exe.to_owned()),
        None => Err(format!(
            "{} is in the Nix store, and an update could remove it. Install slc in a profile \
             or put a link to it on PATH, and run it from there",
            exe.display()
        )),
    }
}

fn environment(manager: Manager) -> Result<Vec<(String, String)>, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path).filter(|dir| dir.is_absolute() && !fleeting(dir));
    let path = env::join_paths(dirs).map_err(|e| e.to_string())?;
    let kept = KEPT.iter().filter_map(|k| Some((*k, env::var_os(k)?)));
    let mut vars = vec![];
    for (name, value) in [("PATH", path)].into_iter().chain(kept) {
        let value = value.into_string().ok();
        let value = value.filter(|v| !v.contains(char::is_control));
        let value = value.ok_or_else(|| format!("${name} has characters a unit cannot hold"))?;
        vars.push((name.to_owned(), value));
    }
    if manager == Manager::Systemd {
        vars.push((INSIDE.into(), "systemd".into()));
    }
    Ok(vars)
}

/// For systemd: in quotes, with its own `%` codes left alone.
fn quoted(text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", text.replace('%', "%%"))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Service {
    pub fn user(job: &'static Job) -> Result<Self, String> {
        let config = config_dir().ok_or("No settings directory")?;
        let folder = match HERE {
            Manager::Systemd => config.with_file_name("systemd/user"),
            Manager::Launchd => {
                let home = env::var_os("HOME").map(PathBuf::from);
                let home = home.filter(|h| h.is_absolute()).ok_or("Set HOME")?;
                home.join("Library/LaunchAgents")
            }
        };
        Ok(Self {
            job,
            manager: HERE,
            folder,
            // SAFETY: always succeeds.
            user: unsafe { nix::libc::getuid() },
        })
    }

    /// The files for this slc and the environment of this shell.
    pub fn files(&self) -> Result<Vec<(PathBuf, String)>, String> {
        let exe = env::current_exe().and_then(|exe| exe.canonicalize());
        let exe = exe.map_err(|e| e.to_string())?;
        let program = program(&exe, &env::var_os("PATH").unwrap_or_default())?;
        let program = program.to_str().filter(|p| !p.contains(char::is_control));
        let program = program.ok_or("The path of slc has characters a unit cannot hold")?;
        Ok(self.render(program, &environment(self.manager)?))
    }

    /// The unit that is turned on, or the label of launchd.
    fn unit(&self) -> String {
        let name = self.job.name;
        match (self.manager, self.job.timer) {
            (Manager::Systemd, Some(_)) => format!("slc-{name}.timer"),
            (Manager::Systemd, None) => format!("slc-{name}.service"),
            (Manager::Launchd, _) => format!("dev.subline.slc-{name}"),
        }
    }

    fn mark(&self) -> String {
        format!("Written by slc {} service install", self.job.name)
    }

    fn paths(&self) -> Vec<PathBuf> {
        let mut names = match self.manager {
            Manager::Systemd => vec![format!("slc-{}.service", self.job.name)],
            Manager::Launchd => vec![format!("{}.plist", self.unit())],
        };
        if self.manager == Manager::Systemd && self.job.timer.is_some() {
            names.push(self.unit());
        }
        names.iter().map(|name| self.folder.join(name)).collect()
    }

    fn render(&self, program: &str, vars: &[(String, String)]) -> Vec<(PathBuf, String)> {
        let mark = self.mark();
        let Job {
            name: family,
            word,
            about,
            timer,
            ..
        } = self.job;
        let texts = match self.manager {
            Manager::Systemd => {
                let how = match timer {
                    Some(_) => {
                        "Type=oneshot\n\
                         # Leave a program alone that a run started.\n\
                         KillMode=process\n\
                         # One line for a start or a problem, none for each minute.\n\
                         SyslogLevel=warning\n\
                         LogLevelMax=notice\n"
                    }
                    None => "Restart=on-failure\nRestartSec=60\n",
                };
                let mut service = format!(
                    "# {mark}\n\
                     [Unit]\n\
                     Description={about}\n\n\
                     [Service]\n\
                     ExecStart={} {family} {word}\n\
                     {how}",
                    quoted(program)
                );
                for (name, value) in vars {
                    let _ = writeln!(
                        service,
                        "Environment={}",
                        quoted(&format!("{name}={value}"))
                    );
                }
                let Some(about) = timer else {
                    service += "\n[Install]\nWantedBy=default.target\n";
                    return self.paths().into_iter().zip([service]).collect();
                };
                let timer = format!(
                    "# {mark}\n\
                     [Unit]\n\
                     Description={about}\n\n\
                     [Timer]\n\
                     OnCalendar=*-*-* *:*:00\n\
                     AccuracySec=5s\n\n\
                     [Install]\n\
                     WantedBy=timers.target\n"
                );
                vec![service, timer]
            }
            Manager::Launchd => {
                let mut dict = String::new();
                for (name, value) in vars {
                    let _ = write!(
                        dict,
                        "\n    <key>{}</key>\n    <string>{}</string>",
                        xml(name),
                        xml(value)
                    );
                }
                let when = match timer {
                    Some(_) => {
                        "<key>StartCalendarInterval</key>
  <dict/>
  <key>AbandonProcessGroup</key>
  <true/>"
                    }
                    None => {
                        "<key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>60</integer>"
                    }
                };
                let label = self.unit();
                vec![format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {mark} -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>{family}</string>
    <string>{word}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>{dict}
  </dict>
  {when}
</dict>
</plist>
"#,
                    xml(program)
                )]
            }
        };
        self.paths().into_iter().zip(texts).collect()
    }

    /// The link that turns the unit on.
    fn link(&self) -> Option<PathBuf> {
        let target = match self.job.timer {
            Some(_) => "timers.target.wants",
            None => "default.target.wants",
        };
        let link = self.folder.join(target).join(self.unit());
        (self.manager == Manager::Systemd).then_some(link)
    }

    /// Whether it is there and turned on, by its files alone.
    pub fn installed(&self) -> bool {
        let there = |path: PathBuf| path.symlink_metadata().is_ok();
        self.paths().into_iter().all(there) && self.link().is_none_or(there)
    }

    /// Refuses files that something else wrote.
    fn ours(&self) -> Result<Vec<PathBuf>, String> {
        let mut found = vec![];
        for path in self.paths() {
            if path.symlink_metadata().is_err() {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap_or_default();
            if !text.lines().take(3).any(|line| line.contains(&self.mark())) {
                return Err(format!(
                    "{} was not written by slc. Remove it yourself first",
                    path.display()
                ));
            }
            found.push(path);
        }
        Ok(found)
    }

    pub fn install(&self, files: &[(PathBuf, String)], call: Call) -> Result<(), String> {
        let before = self.ours()?;
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(&self.folder)?;
            let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
            file.write_all(text.as_bytes())?;
            file.persist(path).map(|_| ()).map_err(|e| e.error)
        };
        let result = files
            .iter()
            .try_for_each(|(path, text)| {
                write(path, text).map_err(|e| format!("{} · {e}", path.display()))
            })
            .and_then(|()| self.turn_on(!before.is_empty(), call));
        // Half an installation would claim that the command runs.
        result.map_err(|e| match self.uninstall(call) {
            Ok(_) => format!("{e}. Nothing was left behind"),
            Err(other) => format!("{e}. {other}"),
        })
    }

    fn turn_on(&self, again: bool, call: Call) -> Result<(), String> {
        match self.manager {
            Manager::Systemd => {
                let unit = self.unit();
                call(&["systemctl", "--user", "daemon-reload"])?;
                call(&["systemctl", "--user", "enable", &unit])?;
                // Also takes over a unit that was there and changed.
                call(&["systemctl", "--user", "restart", &unit])
            }
            Manager::Launchd => {
                let domain = format!("gui/{}", self.user);
                if again {
                    let _ = call(&["launchctl", "bootout", &format!("{domain}/{}", self.unit())]);
                }
                let file = self.paths().remove(0);
                call(&["launchctl", "bootstrap", &domain, &file.to_string_lossy()])
            }
        }
    }

    /// Returns the files that were removed. They go even where the service
    /// manager does not answer.
    pub fn uninstall(&self, call: Call) -> Result<Vec<PathBuf>, String> {
        let files = self.ours()?;
        let link = self.link().filter(|l| l.symlink_metadata().is_ok());
        if files.is_empty() && link.is_none() {
            return Ok(files);
        }
        let mut problem = match self.manager {
            Manager::Systemd => {
                call(&["systemctl", "--user", "disable", "--now", &self.unit()]).err()
            }
            Manager::Launchd => {
                let job = format!("gui/{}/{}", self.user, self.unit());
                call(&["launchctl", "bootout", &job]).err()
            }
        };
        let link = link.filter(|l| l.symlink_metadata().is_ok());
        for path in files.iter().chain(&link) {
            if let Err(e) = fs::remove_file(path) {
                problem = Some(format!("{} · {e}", path.display()));
            }
        }
        if self.manager == Manager::Systemd {
            let _ = call(&["systemctl", "--user", "daemon-reload"]);
        }
        match problem {
            None => Ok(files),
            Some(e) => Err(format!(
                "The files are removed, but turning it off failed: {e}"
            )),
        }
    }

    /// Whether the service manager says that it is running.
    pub fn active(&self, call: Call) -> bool {
        let result = match self.manager {
            Manager::Systemd => {
                call(&["systemctl", "--user", "is-active", "--quiet", &self.unit()])
            }
            Manager::Launchd => {
                let job = format!("gui/{}/{}", self.user, self.unit());
                call(&["launchctl", "print", &job])
            }
        };
        self.installed() && result.is_ok()
    }
}

impl Job {
    /// Run a command of the service manager for real.
    pub fn call(&self, words: &[&str]) -> Result<(), String> {
        let output = Command::new(words[0]).args(&words[1..]).output();
        let output = output.map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!(
                    "There is no {} here. Use {} instead",
                    words[0], self.instead
                )
            }
            _ => format!("{} · {e}", words[0]),
        })?;
        if output.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&output.stderr);
        let line = text.trim().lines().next().unwrap_or("it failed").to_owned();
        Err(format!("{} · {line}", words.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, os::unix::fs::symlink};

    const AUTO: &Job = &crate::automation::SERVICE;
    const TELEGRAM: &Job = &crate::telegram::SERVICE;

    fn service(job: &'static Job, manager: Manager, folder: &Path) -> Service {
        Service {
            job,
            manager,
            folder: folder.to_owned(),
            user: 7,
        }
    }

    fn vars() -> Vec<(String, String)> {
        vec![("PATH".into(), "/a b:/50%/\"x\"&<y>".into())]
    }

    #[test]
    fn an_installation_leaves_nothing_behind() {
        for (job, manager) in [AUTO, TELEGRAM]
            .into_iter()
            .flat_map(|job| [(job, Manager::Systemd), (job, Manager::Launchd)])
        {
            let temp = tempfile::tempdir().unwrap();
            let folder = temp.path().join("new");
            let service = service(job, manager, &folder);
            let calls = RefCell::new(vec![]);
            let ok = |words: &[&str]| {
                calls.borrow_mut().push(words.join(" "));
                Ok(())
            };
            let files = service.render("/bin/slc", &vars());
            service.install(&files, &ok).unwrap();
            for (path, text) in &files {
                assert_eq!(&fs::read_to_string(path).unwrap(), text);
            }
            // An update replaces its own files.
            service.install(&files, &ok).unwrap();
            assert_eq!(service.uninstall(&ok).unwrap().len(), files.len());
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
            assert!(service.uninstall(&ok).unwrap().is_empty());
            let calls = calls.take();
            let ends = |what: &str| calls.iter().filter(|c| c.contains(what)).count();
            match manager {
                Manager::Systemd => {
                    assert_eq!((ends(" enable "), ends(" disable ")), (2, 1));
                }
                Manager::Launchd => {
                    assert_eq!((ends(" bootstrap gui/7 "), ends(" bootout ")), (2, 2));
                }
            }

            // A manager that refuses.
            let refuse = |words: &[&str]| match words.contains(&"daemon-reload") {
                true => Ok(()),
                false => Err("no bus".into()),
            };
            assert!(
                service
                    .install(&files, &refuse)
                    .unwrap_err()
                    .contains("no bus")
            );
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
            // A file of someone else.
            fs::write(&files[0].0, "[Service]\n").unwrap();
            assert!(service.install(&files, &ok).is_err());
            assert!(service.uninstall(&ok).is_err());
            assert_eq!(fs::read_to_string(&files[0].0).unwrap(), "[Service]\n");
        }
    }

    #[test]
    fn files_hold_any_path_and_value() {
        let temp = tempfile::tempdir().unwrap();
        let files = service(AUTO, Manager::Systemd, temp.path()).render("/my \"50%\"/slc", &vars());
        let text = &files[0].1;
        assert!(
            text.contains("ExecStart=\"/my \\\"50%%\\\"/slc\" auto tick\n"),
            "{text}"
        );
        assert!(text.contains("Environment=\"PATH=/a b:/50%%/\\\"x\\\"&<y>\"\n"));
        let files = service(AUTO, Manager::Launchd, temp.path()).render("/a&b", &vars());
        assert!(files[0].1.contains("<string>/a&amp;b</string>"));
        assert!(files[0].1.contains("&amp;&lt;y&gt;</string>"));
    }

    #[test]
    fn a_command_without_a_timer_stays_and_starts_again() {
        let folder = Path::new("/units");
        let unit = service(TELEGRAM, Manager::Systemd, folder).render("/slc", &vars());
        assert_eq!(unit.len(), 1);
        assert_eq!(unit[0].0, folder.join("slc-telegram.service"));
        for line in [
            "ExecStart=\"/slc\" telegram serve",
            "Restart=on-failure",
            "WantedBy=default.target",
        ] {
            assert!(unit[0].1.lines().any(|l| l == line), "{line}");
        }
        let agent = service(TELEGRAM, Manager::Launchd, folder).render("/slc", &vars());
        assert!(agent[0].1.contains("<key>KeepAlive</key>"));
        assert!(!agent[0].1.contains("StartCalendarInterval"));
        let timer = service(AUTO, Manager::Systemd, folder).render("/slc", &vars());
        assert!(timer[0].1.contains("Type=oneshot") && timer[1].1.contains("OnCalendar="));
    }

    #[test]
    fn a_path_that_an_update_removes_is_never_written() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let exe = root.join("subline-code");
        fs::write(&exe, "").unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        symlink(&exe, bin.join("slc")).unwrap();
        assert_eq!(program(&exe, bin.as_os_str()), Ok(bin.join("slc")));
        assert_eq!(program(&exe, OsStr::new("")), Ok(exe));
        let store = Path::new("/nix/store/abc-slc/bin/slc");
        let error = program(store, OsStr::new("/nix/store/abc-slc/bin"));
        assert!(error.unwrap_err().contains("Nix store"));
    }
}
