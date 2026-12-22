//! What this machine needs so that slc and its agents work together: programs,
//! their versions, hooks, skills, the daemon, messages and private folders.
//! Looking changes nothing. Each problem has the command that puts it right.
pub mod page;

use crate::{
    agents::catalog, automation, config::config_dir, daemon, sessions, skill::Home, tasks,
    telegram::account::Accounts,
};
use serde_json::{Value, json};
use std::{
    fs, io, os::unix::fs::MetadataExt, path::Path, process::Command, thread, time::Duration,
};
use subline_forge::run::{self, Failure, Limits, Output};
use subline_terminal_proto as wire;

pub const TERMINAL: &str = "subline-terminal";
const QUICK: Limits = Limits {
    time: Duration::from_secs(15),
    bytes: 1024 * 1024,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Good,
    /// Worth knowing, and slc works without it.
    Note,
    Bad,
}

impl State {
    pub fn mark(self) -> &'static str {
        match self {
            Self::Good => "✓",
            Self::Note => "·",
            Self::Bad => "!",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Good => "ok",
            Self::Note => "note",
            Self::Bad => "problem",
        }
    }
}

/// A change of the user's files that a program makes once they agree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub label: &'static str,
    /// Shows it and changes nothing.
    pub look: Vec<String>,
    pub make: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub area: &'static str,
    pub name: String,
    pub state: State,
    pub text: String,
    /// What puts it right, for a person to run.
    pub command: Option<String>,
    pub change: Option<Change>,
}

impl Check {
    fn new(area: &'static str, name: &str, state: State, text: impl Into<String>) -> Self {
        Self {
            area,
            name: name.into(),
            state,
            text: sessions::clean(&text.into()),
            command: None,
            change: None,
        }
    }

    fn with(mut self, command: impl Into<String>) -> Self {
        self.command = Some(command.into());
        self
    }

    fn offers(mut self, change: Change) -> Self {
        self.change = Some(change);
        self
    }

    pub fn json(&self) -> Value {
        json!({
            "area": self.area,
            "name": self.name,
            "state": self.state.name(),
            "text": self.text,
            "command": self.command,
        })
    }
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

pub fn command(words: &[String]) -> Command {
    // This program may not be on PATH, or be another version there.
    let own = (words[0] == "slc").then(|| std::env::current_exe().ok());
    let mut command = match own.flatten() {
        Some(exe) => Command::new(exe),
        None => Command::new(&words[0]),
    };
    command.args(&words[1..]).env("NO_COLOR", "1");
    command
}

fn ask(line: &str) -> Result<Output, Failure> {
    run::run(&mut command(&words(line)), QUICK)
}

fn first_line(out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().chain(out.stderr.lines());
    let mut line = line.map(str::trim).filter(|l| !l.is_empty());
    line.next().unwrap_or_default().chars().take(200).collect()
}

/// The version a program prints. None when it is not there.
fn version(area: &'static str, program: &str) -> Option<Check> {
    match ask(&format!("{program} --version")) {
        Ok(out) if out.success => Some(Check::new(area, program, State::Good, first_line(&out))),
        Ok(out) => {
            let text = format!("--version failed · {}", first_line(&out));
            Some(Check::new(area, program, State::Bad, text))
        }
        Err(Failure::Missing) => None,
        Err(Failure::Timeout) => {
            let text = "Took too long to print its version";
            Some(Check::new(area, program, State::Bad, text))
        }
        Err(_) => Some(Check::new(area, program, State::Bad, "Could not be run")),
    }
}

const TOOLS: &str = "Programs";

fn git() -> Vec<Check> {
    let none = || Check::new(TOOLS, "git", State::Bad, "Not on PATH. slc needs it");
    vec![version(TOOLS, "git").unwrap_or_else(none)]
}

fn forge() -> Vec<Check> {
    let of = |(program, what): (&str, &str)| {
        version(TOOLS, program).unwrap_or_else(|| {
            let text = format!("Not on PATH. Needed for {what}");
            Check::new(TOOLS, program, State::Note, text)
        })
    };
    [("gh", "GitHub"), ("glab", "GitLab")].map(of).into()
}

/// The protocol in `… (protocol 42, …)`.
fn protocol(version: &str) -> Option<u32> {
    let rest = version.split_once("protocol ")?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn terminal() -> Vec<Check> {
    let Some(mut check) = version(TOOLS, TERMINAL) else {
        let text = "Not on PATH. Hooks, messages and new sessions need it";
        return vec![Check::new(TOOLS, TERMINAL, State::Bad, text)];
    };
    if protocol(&check.text).is_some_and(|v| v != wire::VERSION) {
        check.state = State::Bad;
        check.text += &format!(
            " · slc speaks protocol {}. Install versions of both that belong together",
            wire::VERSION
        );
    }
    vec![check]
}

fn service() -> Vec<Check> {
    let check = |state, text: &str| Check::new("Sessions", "daemon", state, text);
    vec![match daemon::connect_existing() {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            check(State::Note, "Not running. The first session starts it")
        }
        Err(e) => check(State::Bad, &format!("Cannot be reached · {e}")),
        Ok(stream) => match sessions::hello(stream) {
            Ok(_) => check(
                State::Good,
                &format!("Answers with protocol {}", wire::VERSION),
            ),
            Err(e) => {
                let error = e.to_string();
                let check = check(State::Bad, &error);
                match error.contains(RESTART) {
                    true => check.with(RESTART),
                    false => check,
                }
            }
        },
    }]
}

/// Only an older service can be updated so. A newer one refuses.
const RESTART: &str = "subline-terminal daemon restart";

/// Agents that have a hook, by the name `subline-terminal hook` takes.
const HOOKED: [&str; 4] = ["claude", "codex", "gemini", "opencode"];

fn agent(agent: &catalog::Agent) -> Vec<Check> {
    let area = "Agents";
    let mut checks: Vec<_> = version(area, agent.program()).into_iter().collect();
    for check in &mut checks {
        check.name = agent.name.clone();
    }
    if HOOKED.contains(&agent.id.as_str()) {
        checks.extend(hook(&agent.id, &agent.name));
    }
    checks
}

/// What is wrong with a hook that is not all there. One that was never set is
/// a choice, and one that no longer works is a problem.
fn lacking(out: &Output) -> (State, String) {
    let text = String::from_utf8_lossy(&out.stdout);
    let never = [" is not set (", ": no hook is set ("];
    if text.lines().any(|l| never.iter().any(|n| l.contains(n))) {
        let text = "Not set, so what it does is only guessed";
        return (State::Note, text.into());
    }
    // `PATH: hook NAME calls PROGRAM, which is not there (what to run)`
    let stray = text.lines().find_map(|l| l.split_once(" calls "));
    if let Some((_, rest)) = stray {
        let what = rest.split(" (").next().unwrap_or(rest);
        return (State::Bad, format!("Calls {}", sessions::clean(what)));
    }
    // `PATH: hook NAME is not set for A, B (what to run)`
    let missing = text.lines().find_map(|l| {
        let (_, events) = l.split_once(" is not set for ")?;
        Some(events.split(" (").next()?.split(", ").count())
    });
    let text = match missing {
        Some(1) => "Not set for 1 event, so what it does is partly guessed".into(),
        Some(n) => format!("Not set for {n} events, so what it does is partly guessed"),
        None => {
            // The lines before it can say what is right.
            let line = text
                .lines()
                .rfind(|l| !l.contains(" is set for every event"));
            let line = line.map_or_else(|| first_line(out), sessions::clean);
            format!("Does not work · {line}")
        }
    };
    (State::Bad, text)
}

fn hook(id: &str, name: &str) -> Option<Check> {
    let out = match ask(&format!("{TERMINAL} hook {id} --check")) {
        Err(Failure::Missing) => return None,
        Err(_) => {
            return Some(Check::new(
                "Agents",
                &format!("{name} hook"),
                State::Bad,
                "Could not be checked",
            ));
        }
        Ok(out) => out,
    };
    let change = |label, option| Change {
        label,
        look: words(&format!("{TERMINAL} hook {id} {option} --dry-run")),
        make: words(&format!("{TERMINAL} hook {id} {option} --yes")),
    };
    let check = |state, text: &str| Check::new("Agents", &format!("{name} hook"), state, text);
    Some(match out.code {
        Some(0) => check(State::Good, "Set. Its sessions show what it does")
            .offers(change("Remove", "--remove")),
        Some(1) => {
            let (state, text) = lacking(&out);
            let check = check(state, &text);
            // Settings that cannot be read are the user's to put right.
            if out.stdout.is_empty() {
                return Some(check);
            }
            check
                .with(format!("{TERMINAL} hook {id} --install"))
                .offers(change("Install", "--install"))
        }
        _ => check(
            State::Bad,
            &format!("Could not be checked · {}", first_line(&out)),
        ),
    })
}

const SKILLS: &str = "Skills";

fn own_skill() -> Vec<Check> {
    let Ok(home) = Home::user() else {
        return vec![];
    };
    let change = |label, look: &str, make: &str| Change {
        label,
        look: words(look),
        make: words(make),
    };
    let copies = home.copies();
    if copies.is_empty() {
        let text = "No agent has it, so none knows the commands of slc";
        return vec![
            Check::new(SKILLS, "subline-code", State::Note, text)
                .with("slc skill install")
                .offers(change(
                    "Install",
                    "slc skill install --dry-run",
                    "slc skill install",
                )),
        ];
    }
    let check = |copy: crate::skill::Copy| {
        let at = copy.folder.display();
        match (copy.differs.is_empty(), copy.link) {
            (true, _) => Check::new(
                SKILLS,
                "subline-code",
                State::Good,
                format!("As in this version · {at}"),
            ),
            (false, None) => {
                let text = format!("Differs from this version's · {at}");
                Check::new(SKILLS, "subline-code", State::Bad, text)
                    .with("slc skill update")
                    .offers(change("Update", "slc skill check", "slc skill update"))
            }
            (false, Some(link)) => {
                let text = format!("Differs, and is a link · {at} leads to {}", link.display());
                Check::new(SKILLS, "subline-code", State::Note, text)
            }
        }
    };
    copies.into_iter().map(check).collect()
}

fn terminal_skill() -> Vec<Check> {
    let out = match ask(&format!("{TERMINAL} skill check")) {
        Ok(out) if matches!(out.code, Some(0 | 1)) => out,
        // Without the program there is a line about that already.
        _ => return vec![],
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let change = |label, make: &str| Change {
        label,
        look: words(&format!("{TERMINAL} skill check")),
        make: words(make),
    };
    // What differs follows each path with a mark before it.
    let copies = text.lines().filter(|l| l.starts_with('/'));
    let checks: Vec<_> = copies
        .map(|line| {
            let at = line.split(": ").next().unwrap_or(line);
            if !line.contains(": differs") {
                return Check::new(
                    SKILLS,
                    TERMINAL,
                    State::Good,
                    format!("As in its version · {at}"),
                );
            }
            if let Some((_, link)) = line.split_once("is a link to ") {
                let text = format!(
                    "Differs, and is a link · {at} leads to {}",
                    sessions::clean(link)
                );
                return Check::new(SKILLS, TERMINAL, State::Note, text);
            }
            let update = format!("{TERMINAL} skill update");
            let text = format!("Differs from its version's · {at}");
            Check::new(SKILLS, TERMINAL, State::Bad, text)
                .with(update.clone())
                .offers(change("Update", &update))
        })
        .collect();
    if !checks.is_empty() {
        return checks;
    }
    let install = format!("{TERMINAL} skill install");
    vec![
        Check::new(SKILLS, TERMINAL, State::Note, "No agent has it")
            .with(install.clone())
            .offers(change("Install", &install)),
    ]
}

fn messages() -> Vec<Check> {
    let area = "Messages";
    let get = |key: &str| {
        let out = ask(&format!("{TERMINAL} config get {key}")).ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        out.success.then_some(text)
    };
    let mut checks = vec![];
    if let Some(states) = get("notify.states") {
        checks.push(match states.trim_matches('"') {
            "off" => Check::new(
                area,
                "notifications",
                State::Note,
                "Off. The setting notify.states of the terminal turns them on",
            ),
            _ => Check::new(
                area,
                "notifications",
                State::Good,
                format!("On, while a window is open · {states}"),
            ),
        });
    }
    if let Some(program) = get("push.command") {
        checks.push(match program.trim_matches(['"', '[', ']']) {
            "" => {
                let text = "Nothing reaches you with no window open. Name a program in the terminal's setting push.command, then test it";
                Check::new(area, "push", State::Note, text).with(format!("{TERMINAL} push --test"))
            }
            // Its arguments can hold a secret.
            _ => Check::new(area, "push", State::Good, "A command is set. Try it with subline-terminal push --test"),
        });
    }
    checks.extend(phone());
    checks
}

/// Questions reach a paired phone only while something listens to it.
fn phone() -> Option<Check> {
    let accounts = Accounts::at(&tasks::state_dir().ok()?);
    let account = accounts.read().ok()??;
    let check = |state, text| Check::new("Messages", "Telegram bot", state, text);
    if account.chats.is_empty() {
        let command = "slc telegram pair";
        return Some(check(State::Note, "Set up, and no chat is paired with it").with(command));
    }
    Some(match accounts.serving() {
        Ok(None) => check(State::Good, "Listens"),
        _ => check(
            State::Bad,
            "Nothing listens, so no question reaches the phone",
        )
        .with("slc telegram service install"),
    })
}

fn automations() -> Vec<Check> {
    let Ok(store) = automation::Store::user() else {
        return vec![];
    };
    let names = store.names().unwrap_or_default();
    let on = |name: &String| store.load(name).is_ok_and(|d| d.enabled);
    match names.iter().filter(|n| on(n)).count() {
        0 => vec![],
        _ if automation::scheduler::on(&store) => {
            let text = "Automations start on time";
            vec![Check::new("Sessions", "schedule", State::Good, text)]
        }
        n => {
            let text = format!(
                "Nothing starts {n} automation{} on time",
                if n == 1 { "" } else { "s" }
            );
            vec![
                Check::new("Sessions", "schedule", State::Bad, text)
                    .with("slc auto service install"),
            ]
        }
    }
}

/// Whether slc can use a folder that has to be private, and others cannot
/// enter it.
fn private(name: &str, path: &Path) -> Option<Check> {
    let meta = fs::symlink_metadata(path).ok()?;
    let at = path.display();
    let check = |state, text| Check::new("Folders", name, state, text);
    // SAFETY: getuid has no preconditions.
    let user = unsafe { nix::libc::getuid() };
    Some(if meta.uid() != user {
        check(State::Bad, format!("Belongs to another user · {at}"))
    } else if meta.is_symlink() || !meta.is_dir() {
        check(State::Bad, format!("Is not a folder of its own · {at}"))
    } else if meta.mode() & 0o077 != 0 {
        let quoted = crate::shell::quote(&path.to_string_lossy());
        check(State::Bad, format!("Other users can enter it · {at}"))
            .with(format!("chmod 700 {quoted}"))
    } else if meta.mode() & 0o700 != 0o700 {
        let quoted = crate::shell::quote(&path.to_string_lossy());
        check(State::Bad, format!("slc may not write there · {at}"))
            .with(format!("chmod 700 {quoted}"))
    } else {
        check(State::Good, format!("Private · {at}"))
    })
}

/// Files that name what slc runs. Reading them is harmless, writing is not.
fn writable(dir: &Path) -> Vec<Check> {
    let names = [catalog::FILE, crate::project_settings::DEFAULTS, ""];
    let open = names
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| fs::metadata(path).is_ok_and(|m| m.mode() & 0o022 != 0));
    open.map(|path| {
        let quoted = crate::shell::quote(path.to_string_lossy().trim_end_matches('/'));
        let text = format!("Other users can change what slc runs · {}", path.display());
        Check::new("Folders", "settings files", State::Bad, text)
            .with(format!("chmod go-w {quoted}"))
    })
    .collect()
}

fn folders() -> Vec<Check> {
    let mut checks = vec![];
    if let Ok(dir) = tasks::state_dir() {
        checks.extend(private("state folder", &dir));
    }
    if let Ok(socket) = daemon::path()
        && let Some(dir) = socket.parent()
    {
        checks.extend(private("daemon folder", dir));
    }
    if let Some(dir) = config_dir() {
        checks.extend(writable(&dir));
    }
    checks
}

/// Everything, in the order to read it. Runs programs, all at the same time.
pub fn checks() -> Vec<Check> {
    let installed: Vec<_> = catalog::catalog()
        .into_iter()
        .filter(catalog::Agent::known)
        .collect();
    let parts: [fn() -> Vec<Check>; 3] = [git, terminal, forge];
    let rest: [fn() -> Vec<Check>; 6] = [
        own_skill,
        terminal_skill,
        service,
        automations,
        messages,
        folders,
    ];
    thread::scope(|scope| {
        let mut all: Vec<_> = parts.iter().map(|part| scope.spawn(part)).collect();
        all.extend(installed.iter().map(|a| scope.spawn(move || agent(a))));
        all.extend(rest.iter().map(|part| scope.spawn(part)));
        let done = all.into_iter().map(|t| t.join().unwrap_or_default());
        let mut checks: Vec<_> = done.flatten().collect();
        if installed.is_empty() {
            let text = "No known agent on PATH";
            checks.push(Check::new("Agents", "agents", State::Note, text));
        }
        // Parts of one area come together.
        let order: Vec<_> = checks.iter().map(|c| c.area).collect();
        checks.sort_by_key(|c| order.iter().position(|a| *a == c.area));
        checks
    })
}

/// What a change would do, from its own program. That ends with 1 when
/// something differs, and an error alone has nothing on its output.
pub fn look(words: &[String]) -> Result<String, String> {
    perform(words, |out| {
        out.success || out.code == Some(1) && !out.stdout.is_empty()
    })
}

/// Make a change. What the program said, and whether it worked.
pub fn make(words: &[String]) -> Result<String, String> {
    perform(words, |out| out.success)
}

fn perform(words: &[String], worked: impl Fn(&Output) -> bool) -> Result<String, String> {
    let limits = Limits {
        time: Duration::from_secs(30),
        ..QUICK
    };
    match run::run(&mut command(words), limits) {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text += &out.stderr;
            match worked(&out) {
                true => Ok(text),
                false => Err(text),
            }
        }
        Err(Failure::Missing) => Err(format!("{} is not on PATH", words[0])),
        Err(Failure::Timeout) => Err(format!("{} took too long", words[0])),
        Err(Failure::TooLarge) => Err(format!("{} printed too much", words[0])),
        Err(Failure::Other(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_folder_others_can_enter_is_named_with_its_command() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("a b");
        fs::create_dir(&dir).unwrap();
        let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o755);
        let check = private("state", &dir).unwrap();
        assert_eq!(check.state, State::Bad);
        let expected = format!("chmod 700 '{}'", dir.display());
        assert_eq!(check.command.unwrap(), expected);
        mode(0o500);
        let check = private("state", &dir).unwrap();
        assert!(
            check.text.starts_with("slc may not write"),
            "{}",
            check.text
        );
        assert_eq!(check.command.unwrap(), expected);
        mode(0o700);
        assert_eq!(private("state", &dir).unwrap().state, State::Good);
        assert!(private("state", &temp.path().join("none")).is_none());
        assert!(writable(&dir).is_empty());
        let file = dir.join(catalog::FILE);
        fs::write(&file, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        let found = writable(&dir);
        assert!(
            found[0]
                .command
                .as_deref()
                .unwrap()
                .starts_with("chmod go-w")
        );
    }

    #[test]
    fn the_protocol_is_read_from_the_version() {
        let line = "subline-terminal 0.2.0 (protocol 42, subline-terminald build 1-1.0)";
        assert_eq!(protocol(line), Some(42));
        assert_eq!(protocol("subline-terminal 0.1"), None);
    }

    #[test]
    fn a_unit_test_reaches_no_daemon() {
        assert_eq!(service()[0].state, State::Note);
    }
}
