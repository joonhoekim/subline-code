//! Named texts the user runs in a new terminal tab or puts into an open
//! session. A repository can offer some, and each waits for approval.
pub mod dialog;
mod form;
mod quoting;
mod repository;
mod send;

pub use send::send;

use crate::{
    config::setting,
    config_dir,
    project_settings::environment,
    sessions::{self, Start, clean},
    state_file::{Directory, StateFile},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const FILE: StateFile = StateFile {
    name: "quick.json",
    label: "Quick commands",
    limit: 1024 * 1024,
};
const APPROVED: StateFile = StateFile {
    name: "quick-approved.json",
    label: "Approvals",
    limit: 4 * 1024 * 1024,
};
const TEXT_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Run {
    /// In a shell of its own, in a new tab.
    #[default]
    Tab,
    /// Into the open session, for the user to finish and send.
    Insert,
    /// Into the open session, followed by Enter.
    Send,
}

impl Run {
    pub const ALL: [Self; 3] = [Self::Tab, Self::Insert, Self::Send];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tab => "New tab",
            Self::Insert => "Insert",
            Self::Send => "Insert + Enter",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quick {
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub run: Run,
    /// The main checkout it belongs to. None offers it everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
}

impl Quick {
    pub fn check(&self) -> Result<(), String> {
        // The user reads the text before agreeing to it.
        let hidden = |c: char| crate::project_settings::hidden(c);
        let control = |c: char| c.is_control() && c != '\n' && c != '\t' || hidden(c);
        Err(if self.name.trim().is_empty() {
            "Enter a name"
        } else if self.name.len() > 200 || self.name.contains(|c: char| c.is_control() || hidden(c))
        {
            "Use a name of up to 200 bytes on one line"
        } else if self.text.trim().is_empty() {
            "Enter the text"
        } else if self.text.len() > TEXT_LIMIT {
            "Use a text of up to 64 KB"
        } else if self.text.contains(control) {
            "Use text without control or invisible characters"
        } else if self.project.as_ref().is_some_and(|p| p.to_str().is_none()) {
            "The project's path is not UTF-8. Offer it in all projects"
        } else {
            return Ok(());
        }
        .into())
    }

    /// What an approval covers: the text and what happens with it.
    fn consent(&self) -> String {
        format!("{:?}\n{}", self.run, self.text)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    User,
    Repository { approved: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub quick: Quick,
    pub source: Source,
}

#[derive(Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub problem: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contents {
    commands: Vec<Quick>,
}

fn parse(text: Option<String>) -> Result<Vec<Quick>, String> {
    let Some(text) = text else { return Ok(vec![]) };
    let contents: Contents = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    for quick in &contents.commands {
        quick
            .check()
            .map_err(|e| format!("{:?} · {e}", quick.name))?;
    }
    Ok(contents.commands)
}

fn own() -> Result<Vec<Quick>, String> {
    parse(setting(FILE.name)?).map_err(|e| format!("slc/{} · {e}", FILE.name))
}

fn combine(own: Vec<Quick>, shared: Vec<Quick>, project: &Path, approved: &[String]) -> Vec<Entry> {
    let here = |q: &Quick| q.project.as_deref().is_none_or(|p| p == project);
    let mine = own.into_iter().filter(here).map(|quick| Entry {
        quick,
        source: Source::User,
    });
    let theirs = shared.into_iter().map(|quick| Entry {
        source: Source::Repository {
            approved: approved.contains(&quick.consent()),
        },
        quick,
    });
    mine.chain(theirs).collect()
}

/// Everything offered in a project. Reads files, so call it away from the
/// input thread.
pub fn load(project: &Path) -> Listing {
    let mut problem = None;
    let mut keep = |result: Result<Vec<Quick>, String>| {
        result.unwrap_or_else(|e| {
            problem.get_or_insert(e);
            vec![]
        })
    };
    let own = keep(own());
    let shared = keep(repository::read(project));
    // Without the record everything counts as not approved.
    let approved = crate::tasks::state_dir()
        .ok()
        .and_then(|dir| approvals(&dir).ok())
        .and_then(|mut all| all.remove(project.to_str()?))
        .unwrap_or_default();
    Listing {
        entries: combine(own, shared, project, &approved),
        problem,
    }
}

fn approvals(dir: &Path) -> io::Result<BTreeMap<String, Vec<String>>> {
    Ok(match APPROVED.read(dir)? {
        Some(bytes) => serde_json::from_slice(&bytes)?,
        None => BTreeMap::new(),
    })
}

fn approve_in(dir: &Path, project: &Path, quick: &Quick) -> Result<(), String> {
    let project = project.to_str().ok_or("The project's path is not UTF-8")?;
    let save = || -> io::Result<()> {
        let dir = Directory::private(dir)?.lock()?;
        // A damaged record grants nothing, so starting over loses nothing.
        let mut all = approvals(dir.path()).unwrap_or_default();
        let texts = all.entry(project.into()).or_default();
        let consent = quick.consent();
        if !texts.contains(&consent) {
            texts.push(consent);
        }
        APPROVED.write(&dir, &serde_json::to_vec(&all)?)
    };
    save().map_err(|e| format!("Cannot save the approval · {e}"))
}

/// Record that the user read this text and wants it to run in the project.
pub fn approve(project: &Path, quick: &Quick) -> Result<(), String> {
    let dir = crate::tasks::state_dir().map_err(|e| e.to_string())?;
    approve_in(&dir, project, quick)
}

/// Change the user's file. Other windows and commands wait meanwhile.
pub fn change(edit: impl FnOnce(&mut Vec<Quick>) -> Result<(), String>) -> Result<(), String> {
    let dir = config_dir().ok_or("No configuration folder")?;
    let failed = |e: io::Error| format!("slc/{} · {e}", FILE.name);
    let dir = Directory::config(&dir)
        .and_then(Directory::lock)
        .map_err(failed)?;
    if dir.path().join(FILE.name).is_symlink() {
        return Err(format!(
            "slc/{} is a link. Edit the file it names",
            FILE.name
        ));
    }
    let mut commands = own()?;
    edit(&mut commands)?;
    for quick in &commands {
        quick.check()?;
    }
    let text = serde_json::to_vec_pretty(&Contents { commands }).map_err(|e| e.to_string())?;
    FILE.write(&dir, &text).map_err(failed)
}

/// The entry as the user saw it, or an error when it changed meanwhile.
pub fn find(commands: &[Quick], seen: &Quick) -> Result<usize, String> {
    commands
        .iter()
        .position(|q| q == seen)
        .ok_or_else(|| "It was changed elsewhere. Open the list again".into())
}

/// What the placeholders stand for.
#[derive(Clone, Debug, Default)]
pub struct Values {
    pub worktree: PathBuf,
    pub branch: Option<String>,
    pub file: Option<PathBuf>,
}

/// Fill in `{worktree}`, `{branch}` and `{file}`. A name after `$` belongs to
/// the shell and stays. With `quote` each value is one word for a shell.
pub fn expand(text: &str, values: &Values, quote: bool) -> Result<String, String> {
    let path = |p: &Path| {
        p.to_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("Not a UTF-8 path: {}", clean(&p.to_string_lossy())))
    };
    let mut result = String::new();
    let mut quoting = quoting::Quoting::default();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let shell = rest[..at].ends_with('$');
        result += &rest[..at];
        quoting.read(&rest[..at]);
        rest = &rest[at..];
        let name = ["{worktree}", "{branch}", "{file}"]
            .into_iter()
            .find(|name| !shell && rest.starts_with(name));
        let Some(name) = name else {
            result.push('{');
            quoting.read("{");
            rest = &rest[1..];
            continue;
        };
        if quote && !quoting.plain() {
            return Err(format!("Write {name} outside quotes. It is quoted already"));
        }
        let value = match name {
            "{worktree}" => path(&values.worktree)?,
            "{branch}" => values
                .branch
                .clone()
                .ok_or("{branch} needs a Git worktree on a branch")?,
            _ => path(values.file.as_deref().ok_or("Open a file to use {file}")?)?,
        };
        if value.contains(char::is_control) {
            return Err(format!("{name} has control characters"));
        }
        result += &if quote {
            crate::shell::quote(&value)
        } else {
            value
        };
        quoting.word();
        rest = &rest[name.len()..];
    }
    Ok(result + rest)
}

// Ctrl+C ends the command but not this script. A trap that does something is
// reset in the programs it starts. The user's shell follows, so the output
// stays and the tab is useful afterwards.
const SCRIPT: &str = r#"printf '%s\n\n' "$1"
trap : INT
(eval "$1")
code=$?
trap - INT
printf '\n[exit code %s]\n' "$code"
exec "${SHELL:-/bin/sh}"
"#;

/// Run an expanded text in a session of its own.
pub fn start(project: &Path, root: &Path, name: &str, text: String) -> Result<u64, String> {
    let name: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let name = name.trim_matches('-');
    let start = Start {
        name: (!name.is_empty()).then(|| name.to_owned()),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            SCRIPT.into(),
            "slc-quick".into(),
            text,
        ],
        vars: &environment(project),
    };
    sessions::start(root, start).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
