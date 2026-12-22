//! `slc telegram serve` as a service of the user: a systemd user unit on Linux
//! and a launchd agent on macOS. Nothing is installed unless the user asks.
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

const UNIT: &str = "slc-telegram.service";
const LABEL: &str = "dev.subline.slc-telegram";
const MARK: &str = "Written by slc telegram service install";
/// What the server needs of the environment of the user's shell.
const KEPT: [&str; 10] = [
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
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Manager {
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
    manager: Manager,
    /// Where the file goes.
    folder: PathBuf,
    user: u32,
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
            "{} is in the Nix store, and an update could remove it. Install slc in a profile or put a link to it on PATH, and run it from there",
            exe.display()
        )),
    }
}

fn environment() -> Result<Vec<(String, String)>, String> {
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
    // A session daemon started from here would end with the service.
    vars.push(("SLC_NO_AUTOSTART".into(), "1".into()));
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
    pub fn user() -> Result<Self, String> {
        let folder = match HERE {
            Manager::Systemd => {
                let config = config_dir().ok_or("No settings directory")?;
                config.with_file_name("systemd/user")
            }
            Manager::Launchd => {
                let home = env::var_os("HOME").map(PathBuf::from);
                let home = home.filter(|h| h.is_absolute()).ok_or("Set HOME")?;
                home.join("Library/LaunchAgents")
            }
        };
        Ok(Self {
            manager: HERE,
            folder,
            // SAFETY: always succeeds.
            user: unsafe { nix::libc::getuid() },
        })
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join(match self.manager {
            Manager::Systemd => UNIT.to_owned(),
            Manager::Launchd => format!("{LABEL}.plist"),
        })
    }

    /// The file for this slc and the environment of this shell.
    pub fn text(&self) -> Result<String, String> {
        let exe = env::current_exe().and_then(|exe| exe.canonicalize());
        let exe = exe.map_err(|e| e.to_string())?;
        let program = program(&exe, &env::var_os("PATH").unwrap_or_default())?;
        let program = program.to_str().filter(|p| !p.contains(char::is_control));
        let program = program.ok_or("The path of slc has characters a unit cannot hold")?;
        Ok(self.render(program, &environment()?))
    }

    fn render(&self, program: &str, vars: &[(String, String)]) -> String {
        match self.manager {
            Manager::Systemd => {
                let mut unit = format!(
                    "# {MARK}\n\
                     [Unit]\n\
                     Description=Reach slc through Telegram\n\n\
                     [Service]\n\
                     ExecStart={} telegram serve\n\
                     Restart=on-failure\n\
                     RestartSec=60\n",
                    quoted(program)
                );
                for (name, value) in vars {
                    let value = quoted(&format!("{name}={value}"));
                    let _ = writeln!(unit, "Environment={value}");
                }
                unit + "\n[Install]\nWantedBy=default.target\n"
            }
            Manager::Launchd => {
                let mut dict = String::new();
                for (name, value) in vars {
                    let (name, value) = (xml(name), xml(value));
                    let _ = write!(
                        dict,
                        "\n    <key>{name}</key>\n    <string>{value}</string>"
                    );
                }
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {MARK} -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>telegram</string>
    <string>serve</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>{dict}
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>60</integer>
</dict>
</plist>
"#,
                    xml(program)
                )
            }
        }
    }

    pub fn installed(&self) -> bool {
        self.path().symlink_metadata().is_ok()
    }

    /// Refuses a file that something else wrote.
    fn ours(&self) -> Result<bool, String> {
        let path = self.path();
        if !self.installed() {
            return Ok(false);
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        if text.lines().take(3).any(|line| line.contains(MARK)) {
            return Ok(true);
        }
        Err(format!(
            "{} was not written by slc. Remove it yourself first",
            path.display()
        ))
    }

    pub fn install(&self, text: &str, call: Call) -> Result<(), String> {
        let again = self.ours()?;
        let write = || {
            fs::create_dir_all(&self.folder)?;
            let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
            file.write_all(text.as_bytes())?;
            file.persist(self.path()).map(drop).map_err(|e| e.error)
        };
        let written = write().map_err(|e| format!("{} · {e}", self.path().display()));
        // Half an installation would claim that the server runs.
        written
            .and_then(|()| self.turn_on(again, call))
            .map_err(|e| match self.uninstall(call) {
                Ok(_) => format!("{e}. Nothing was left behind"),
                Err(other) => format!("{e}. {other}"),
            })
    }

    fn turn_on(&self, again: bool, call: Call) -> Result<(), String> {
        match self.manager {
            Manager::Systemd => {
                call(&["systemctl", "--user", "daemon-reload"])?;
                call(&["systemctl", "--user", "enable", UNIT])?;
                call(&["systemctl", "--user", "restart", UNIT])
            }
            Manager::Launchd => {
                let domain = format!("gui/{}", self.user);
                if again {
                    let _ = call(&["launchctl", "bootout", &format!("{domain}/{LABEL}")]);
                }
                let file = self.path();
                call(&["launchctl", "bootstrap", &domain, &file.to_string_lossy()])
            }
        }
    }

    /// False when there was none. The file goes even where the service manager
    /// does not answer.
    pub fn uninstall(&self, call: Call) -> Result<bool, String> {
        if !self.ours()? {
            return Ok(false);
        }
        let mut problem = match self.manager {
            Manager::Systemd => call(&["systemctl", "--user", "disable", "--now", UNIT]).err(),
            Manager::Launchd => {
                let job = format!("gui/{}/{LABEL}", self.user);
                call(&["launchctl", "bootout", &job]).err()
            }
        };
        if let Err(e) = fs::remove_file(self.path()) {
            problem = Some(format!("{} · {e}", self.path().display()));
        }
        if self.manager == Manager::Systemd {
            let _ = call(&["systemctl", "--user", "daemon-reload"]);
        }
        match problem {
            None => Ok(true),
            Some(e) => Err(format!("Turning it off failed: {e}")),
        }
    }
}

/// Run a command of the service manager for real.
pub fn call(words: &[&str]) -> Result<(), String> {
    let output = Command::new(words[0]).args(&words[1..]).output();
    let output = output.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!(
                "There is no {} here. Use slc telegram serve instead",
                words[0]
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn an_installation_replaces_its_own_file_and_leaves_nothing_behind() {
        for manager in [Manager::Systemd, Manager::Launchd] {
            let temp = tempfile::tempdir().unwrap();
            let service = Service {
                manager,
                folder: temp.path().join("new"),
                user: 7,
            };
            let calls = RefCell::new(vec![]);
            let ok = |words: &[&str]| {
                calls.borrow_mut().push(words.join(" "));
                Ok(())
            };
            let vars = [("PATH".to_owned(), "/a b:/50%/\"x\"&<y>".to_owned())];
            let text = service.render("/my 50%/slc", &vars);
            match manager {
                Manager::Systemd => {
                    assert!(text.contains("ExecStart=\"/my 50%%/slc\" telegram serve\n"));
                    assert!(
                        text.contains("\"PATH=/a b:/50%%/\\\"x\\\"&<y>\"\n"),
                        "{text}"
                    );
                }
                Manager::Launchd => assert!(text.contains("\"x\"&amp;&lt;y&gt;</string>")),
            }
            service.install(&text, &ok).unwrap();
            service.install(&text, &ok).unwrap();
            assert_eq!(fs::read_to_string(service.path()).unwrap(), text);
            assert_eq!(service.uninstall(&ok), Ok(true));
            assert_eq!(service.uninstall(&ok), Ok(false));
            assert!(!service.installed() && !calls.take().is_empty());

            let refuse = |_: &[&str]| Err("no bus".to_owned());
            let error = service.install(&text, &refuse).unwrap_err();
            assert!(error.contains("no bus") && !service.installed(), "{error}");
            fs::write(service.path(), "[Service]\n").unwrap();
            assert!(service.install(&text, &ok).is_err());
            assert!(service.uninstall(&ok).is_err());
            assert_eq!(fs::read_to_string(service.path()).unwrap(), "[Service]\n");
        }
    }

    #[test]
    fn a_path_that_an_update_removes_is_never_written() {
        let store = Path::new("/nix/store/abc-slc/bin/slc");
        let error = program(store, OsStr::new("/nix/store/abc-slc/bin"));
        assert!(error.unwrap_err().contains("Nix store"));
        let kept = Path::new("/opt/slc");
        assert_eq!(program(kept, OsStr::new("")), Ok(kept.to_owned()));
    }
}
