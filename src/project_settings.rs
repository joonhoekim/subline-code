//! Settings of one project, kept for its main checkout. The user's own file
//! wins over the `.slc.toml` that the repository may contain. What the
//! repository would run waits for the user's approval of its exact text.
mod agents;
mod approval;
mod file;
mod instructions;
mod keys;
pub mod page;

pub use file::{Problem, read as read_file, unknown};
pub use keys::{KEYS, Key, Kind, Value, find, hidden, variable};

use crate::{
    agents::options::Options, config_dir, instructions::Instruction, state_file::Directory, tasks,
};
use file::Contents;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

/// The file a team can share. The one in the main checkout counts.
pub const SHARED: &str = ".slc.toml";
const PRIVATE: &str = "settings.toml";
/// How agents start in every project.
pub const DEFAULTS: &str = "defaults.toml";

/// Where the user's files and approvals are kept.
#[derive(Clone, Debug)]
pub struct Stores {
    config: Option<PathBuf>,
    state: Option<PathBuf>,
}

/// Which file a change goes to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// The user's own for one project.
    Private,
    /// The one in the repository.
    Shared,
    /// The user's own for every project.
    Everywhere,
}

/// The variables every session of a project gets. Reads files.
pub fn environment(project: &Path) -> Vec<Vec<u8>> {
    Stores::user().load(project).environment()
}

impl Stores {
    /// The folders for the user's settings and for state, as `user` found them.
    pub fn folders(&self) -> Option<(&Path, &Path)> {
        self.config.as_deref().zip(self.state.as_deref())
    }

    pub fn user() -> Self {
        Self {
            config: config_dir(),
            state: tasks::state_dir().ok(),
        }
    }

    #[cfg(test)]
    pub fn at(root: &Path) -> Self {
        Self {
            config: Some(root.join("config")),
            state: Some(root.join("state")),
        }
    }

    #[cfg(test)]
    pub fn state_dir(&self) -> Option<PathBuf> {
        self.state.clone()
    }

    /// The user's file for a project. It may not exist yet.
    pub fn private(&self, project: &Path) -> Result<PathBuf, String> {
        let dir = self.config.as_ref().ok_or("No settings directory")?;
        Ok(dir.join("projects").join(id(project)).join(PRIVATE))
    }

    fn approvals(&self, project: &Path) -> Result<PathBuf, String> {
        let dir = self.state.as_ref().ok_or("No state directory")?;
        Ok(dir.join("approvals").join(id(project)))
    }

    /// Create the user's file with every key in a comment, for an editor.
    pub fn start_private(&self, project: &Path) -> Result<PathBuf, String> {
        let path = self.private(project)?;
        let dir = lock(&path)?;
        if !path.exists() {
            file::replace(&dir, &path, &template(project))?;
        }
        path.canonicalize().map_err(|e| failed(&path, e))
    }

    /// Store a value, or drop it with None, and leave the rest of the file as
    /// it is. `name` is a key or `env.NAME`.
    pub fn change(
        &self,
        project: &Path,
        shared: bool,
        name: &str,
        value: Option<Value>,
    ) -> Result<(), String> {
        let place = if shared {
            Place::Shared
        } else {
            Place::Private
        };
        self.write(project, place, value.is_none(), |path, text| {
            file::edit(path, text, shared, name, value)
        })
    }

    /// The user's file for every project.
    pub fn defaults(&self) -> Result<PathBuf, String> {
        let dir = self.config.as_ref().ok_or("No settings directory")?;
        Ok(dir.join(DEFAULTS))
    }

    /// Change the options of an agent in one file. `change` gets what the
    /// file has now.
    pub fn change_agent(
        &self,
        project: &Path,
        place: Place,
        agent: &str,
        change: impl FnOnce(&mut Options) -> Result<(), String>,
    ) -> Result<(), String> {
        let shared = place == Place::Shared;
        self.write(project, place, false, |path, text| {
            let mut contents = Contents::parse(path, text, shared);
            let mut options = contents.agents.remove(agent).unwrap_or_default();
            change(&mut options)?;
            file::edit_agent(path, text, shared, agent, &options)
        })
    }

    /// Change what agents are told for one kind of work in one of the user's
    /// own files. `change` gets what the file has now.
    pub fn change_instruction(
        &self,
        project: &Path,
        place: Place,
        id: &str,
        change: impl FnOnce(&mut Instruction),
    ) -> Result<(), String> {
        self.write(project, place, false, |path, text| {
            let mut contents = Contents::parse(path, text, place == Place::Shared);
            let mut new = contents.instructions.remove(id).unwrap_or_default();
            change(&mut new);
            file::edit_instruction(path, text, id, &new)
        })
    }

    fn write(
        &self,
        project: &Path,
        place: Place,
        only_present: bool,
        edit: impl FnOnce(&Path, &str) -> Result<String, String>,
    ) -> Result<(), String> {
        let (path, dir) = match place {
            Place::Shared => {
                let path = project.join(SHARED);
                let dir = Directory::config(project)
                    .and_then(Directory::lock)
                    .map_err(|e| failed(&path, e))?;
                (path, dir)
            }
            Place::Private | Place::Everywhere => {
                let path = match place {
                    Place::Private => self.private(project)?,
                    _ => self.defaults()?,
                };
                let dir = lock(&path)?;
                (path, dir)
            }
        };
        let old = file::read(&path)?;
        let text = match (&old, place) {
            (Some(text), _) => text.clone(),
            (None, _) if only_present => return Ok(()),
            (None, Place::Shared) => String::new(),
            (None, Place::Private) => heading(project),
            (None, Place::Everywhere) => "# How slc starts agents in every project\n".into(),
        };
        let new = edit(&path, &text)?;
        if old.as_ref() != Some(&new) {
            file::replace(&dir, &path, &new)?;
        }
        Ok(())
    }

    /// Record that the user read this text and wants it to run.
    pub fn approve(&self, project: &Path, key: &str, text: &str) -> Result<(), String> {
        approval::add(&self.approvals(project)?, key, text)
    }

    pub fn load(&self, project: &Path) -> Settings {
        let mut settings = Settings {
            project: project.to_owned(),
            private: Contents::default(),
            shared: Contents::default(),
            defaults: Contents::default(),
            session: vec![],
            approved: BTreeMap::new(),
            problems: vec![],
        };
        match self.private(project) {
            Ok(path) => settings.private = Contents::load(&path, false),
            Err(e) => settings.problems.push(Problem::general(e)),
        }
        settings.shared = Contents::load(&project.join(SHARED), true);
        if let Ok(path) = self.defaults() {
            settings.defaults = Contents::load(&path, false);
        }
        for contents in [&settings.private, &settings.shared, &settings.defaults] {
            settings.problems.extend(contents.problems.iter().cloned());
        }
        match self
            .approvals(project)
            .and_then(|dir| approval::read(&dir).map_err(|e| failed(&dir, e)))
        {
            Ok(approved) => settings.approved = approved,
            // Without the record everything counts as not approved.
            Err(e) => settings.problems.push(Problem::general(e)),
        }
        settings
    }
}

fn failed(path: &Path, e: io::Error) -> String {
    format!("{} · {e}", path.display())
}

fn lock(path: &Path) -> Result<Directory, String> {
    let dir = path.parent().unwrap_or(path);
    Directory::config(dir)
        .and_then(Directory::lock)
        .map_err(|e| failed(dir, e))
}

/// The folder name for a person, and a hash because names repeat.
fn id(project: &Path) -> String {
    let name: String = project
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let hash = Sha256::digest(project.as_os_str().as_bytes());
    let hash: String = hash[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("{name}-{hash}")
}

fn heading(project: &Path) -> String {
    let path = project.to_string_lossy().replace(char::is_control, " ");
    format!("# slc settings for {path}\n")
}

fn template(project: &Path) -> String {
    let mut text = heading(project);
    text += "# These win over .slc.toml in the main checkout. Remove a # to set a value.\n";
    for key in KEYS {
        text += &format!("\n# {}\n# {}\n", key.description, key.example);
    }
    text
}

/// A command the project wants to run at some point.
#[derive(Clone, Debug, PartialEq)]
pub enum Script {
    None,
    Ready(String),
    /// From the repository's file, and the user has not approved this text.
    Unapproved(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Default,
    Private,
    Shared,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Private => "private",
            Self::Shared => "shared",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub project: PathBuf,
    private: Contents,
    shared: Contents,
    defaults: Contents,
    session: Vec<Vec<u8>>,
    approved: BTreeMap<String, String>,
    /// What could not be used. The rest still applies.
    pub problems: Vec<Problem>,
}

impl Settings {
    /// Names nobody knows here. They stay in the file.
    pub fn unknown(&self) -> impl Iterator<Item = &Problem> {
        self.private.unknown.iter().chain(&self.shared.unknown)
    }

    pub fn value(&self, key: &str) -> (Option<&Value>, Source) {
        if let Some(value) = self.private.values.get(key) {
            (Some(value), Source::Private)
        } else if let Some(value) = self.shared.values.get(key) {
            (Some(value), Source::Shared)
        } else {
            (None, Source::Default)
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.value(key).0 {
            Some(Value::Text(text)) if !text.is_empty() => Some(text),
            _ => None,
        }
    }

    /// Where a new branch starts. None means the source checkout's HEAD.
    pub fn base(&self) -> Option<&str> {
        self.text("base")
    }

    pub fn copy(&self) -> &[String] {
        match self.value("copy").0 {
            Some(Value::List(list)) => list,
            _ => &[],
        }
    }

    /// In bytes.
    pub fn copy_limit(&self) -> u64 {
        match self.value("copy_limit_mb").0 {
            Some(Value::Number(mb)) => mb.saturating_mul(1 << 20),
            _ => keys::COPY_LIMIT_MB << 20,
        }
    }

    /// Whether an agent starts only after the setup command succeeded.
    pub fn waits(&self) -> bool {
        !matches!(self.value("wait_for_setup").0, Some(Value::Switch(false)))
    }

    /// The setup or archive command.
    pub fn script(&self, key: &str) -> Script {
        let (Some(text), source) = (self.text(key), self.value(key).1) else {
            return Script::None;
        };
        let approved = self.approved.get(key).map(String::as_str) == Some(text);
        if source == Source::Private || approved {
            Script::Ready(text.to_owned())
        } else {
            Script::Unapproved(text.to_owned())
        }
    }

    fn table(contents: &Contents) -> BTreeMap<String, String> {
        match contents.values.get("env") {
            Some(Value::Table(table)) => table.clone(),
            _ => BTreeMap::new(),
        }
    }

    /// Every variable with its value and where it comes from, approved or not.
    pub fn variables(&self) -> BTreeMap<String, (String, Source)> {
        let shared = Self::table(&self.shared).into_iter();
        let mut all: BTreeMap<_, _> = shared.map(|(k, v)| (k, (v, Source::Shared))).collect();
        let private = Self::table(&self.private).into_iter();
        all.extend(private.map(|(k, v)| (k, (v, Source::Private))));
        all
    }

    /// The repository's variables as text to approve. A variable can make a
    /// program run another one, so they need the same consent as a command.
    fn shared_environment(&self) -> Option<String> {
        let table = Self::table(&self.shared);
        let lines: Vec<_> = table.iter().map(|(k, v)| format!("{k}={v}")).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// The text of the repository's variables while they are not approved.
    pub fn unapproved_environment(&self) -> Option<String> {
        let text = self.shared_environment()?;
        (self.approved.get("env") != Some(&text)).then_some(text)
    }

    /// The text that waits for approval under a key, if any.
    pub fn unapproved(&self, key: &str) -> Option<String> {
        match key {
            "env" => self.unapproved_environment(),
            _ if key.starts_with("instructions.") => {
                let text = self.suggested(key.strip_prefix("instructions.")?)?;
                (self.approved.get(key) != Some(text)).then(|| text.clone())
            }
            _ if find(key).is_none_or(|k| k.kind != Kind::Command) => None,
            _ => match self.script(key) {
                Script::Unapproved(text) => Some(text),
                _ => None,
            },
        }
    }

    /// `NAME=value` for the sessions slc starts in this project.
    pub fn environment(&self) -> Vec<Vec<u8>> {
        let shared = self.unapproved_environment().is_none();
        self.variables()
            .into_iter()
            .filter(|(_, (_, source))| shared || *source == Source::Private)
            .map(|(name, (value, _))| format!("{name}={value}").into_bytes())
            .chain(self.session.iter().cloned())
            .collect()
    }

    /// How an agent starts here: the user's choice for this project, then the
    /// repository's, then the user's for every project.
    pub fn agent(&self, id: &str) -> Options {
        let of = |contents: &Contents| contents.agents.get(id).cloned().unwrap_or_default();
        of(&self.private)
            .over(&of(&self.shared))
            .over(&of(&self.defaults))
    }

    /// The repository's text for a kind of work, where the user has none for
    /// this project.
    fn suggested(&self, id: &str) -> Option<&String> {
        let own = self.private.instructions.get(id);
        let suggested = self.shared.instructions.get(id)?.text.as_ref();
        suggested.filter(|_| own.is_none_or(|own| own.text.is_none()))
    }

    /// What an agent is told: the user's choice for this project, then what
    /// `instruction_below` finds.
    pub fn instruction(&self, id: &str) -> Instruction {
        let own = self.own_instruction(id, Place::Private);
        let below = self.instruction_below(id);
        // An empty name takes back the choice for every project.
        let agent = own.agent.or(below.agent).filter(|a| !a.is_empty());
        Instruction {
            agent,
            text: own.text.or(below.text),
        }
    }

    /// The text of the repository once it is approved, then the user's choice
    /// for every project.
    pub fn instruction_below(&self, id: &str) -> Instruction {
        let all = self.own_instruction(id, Place::Everywhere);
        let shared = self.own_instruction(id, Place::Shared).text;
        let shared = shared.filter(|t| self.agreed(&crate::instructions::key(id), t));
        Instruction {
            agent: all.agent,
            text: shared.or(all.text),
        }
    }

    /// What one of the files says about it.
    pub fn own_instruction(&self, id: &str, place: Place) -> Instruction {
        let contents = match place {
            Place::Private => &self.private,
            Place::Shared => &self.shared,
            Place::Everywhere => &self.defaults,
        };
        contents.instructions.get(id).cloned().unwrap_or_default()
    }

    /// Whether the user agreed to this text under this key before.
    pub fn agreed(&self, key: &str, text: &str) -> bool {
        self.approved.get(key).is_some_and(|t| t == text)
    }

    /// Whether the user agreed to any text under this key.
    pub fn answered(&self, key: &str) -> bool {
        self.approved.contains_key(key)
    }

    /// An error when a file of the user's cannot be read at all. An agent that
    /// started then would lose what the file says it may do.
    pub fn readable(&self) -> Result<(), String> {
        let mut own = [&self.private, &self.defaults].into_iter();
        let whole = own.find_map(|c| c.problems.iter().find(|p| p.key.is_none()));
        whole.map_or(Ok(()), |problem| Err(problem.to_string()))
    }

    /// Where the value of an option comes from.
    pub fn agent_source(&self, id: &str, option: &str) -> Option<Place> {
        [
            (&self.private, Place::Private),
            (&self.shared, Place::Shared),
            (&self.defaults, Place::Everywhere),
        ]
        .into_iter()
        .find(|(contents, _)| {
            let options = contents.agents.get(id);
            options.is_some_and(|o| o.text(option).is_some())
        })
        .map(|(_, place)| place)
    }

    /// Variables of the program that the session is for. They come after those
    /// of the project.
    pub fn add_variables(&mut self, vars: Vec<Vec<u8>>) {
        self.session.extend(vars);
    }

    /// The folder for a new worktree of `branch`.
    pub fn folder(&self, branch: &str) -> PathBuf {
        let template = self.text("worktrees").unwrap_or(keys::WORKTREES);
        folder(&self.project, template, branch)
    }
}

fn folder(project: &Path, template: &str, branch: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let (start, template) = match (template.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => (home, rest),
        _ => (project.to_owned(), template),
    };
    let name = project.file_name().unwrap_or_default();
    let branch = branch.replace('/', "-");
    let mut path = OsString::new();
    let mut rest = template;
    while let Some((at, mark)) = ["{project}", "{branch}"]
        .iter()
        .filter_map(|mark| rest.find(mark).map(|at| (at, *mark)))
        .min()
    {
        path.push(&rest[..at]);
        if mark == "{project}" {
            path.push(name);
        } else {
            path.push(&branch);
        }
        rest = &rest[at + mark.len()..];
    }
    path.push(rest);
    // The project path is canonical, so `..` can be resolved by its text.
    let mut result = PathBuf::new();
    for part in start.join(path).components() {
        match part {
            Component::ParentDir => drop(result.pop()),
            Component::CurDir => {}
            part => result.push(part),
        }
    }
    result
}

#[cfg(test)]
mod tests;
