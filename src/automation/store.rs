//! Where automations are kept. Definitions are in the configuration folder,
//! what happened to them in the state folder.
use super::{
    definition::{self, Changes, Definition, HEADING},
    schedule::{self, Rule, second},
};
use crate::{
    config_dir,
    project_settings::Stores,
    state_file::{Directory, StateFile},
    tasks,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;

const MARKS: StateFile = StateFile {
    name: "schedule.json",
    label: "Schedule",
    limit: 4096,
};

#[derive(Clone, Debug)]
pub struct Store {
    config: PathBuf,
    state: PathBuf,
}

/// A name, with the reason where its file cannot be used.
pub type Listed = (String, Result<Definition, String>);

/// Refuses a definition before it is written.
type Check<'a> = &'a dyn Fn(&Definition) -> Result<(), String>;

/// How far the schedule was handled. Times are seconds since 1970.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marks {
    /// The schedule these times are for.
    schedule: String,
    on: bool,
    /// When the schedule was set or turned on.
    since: i64,
    /// Every time up to here ran, was skipped or was missed.
    pub done: i64,
}

impl Marks {
    fn new(definition: &Definition, now: Timestamp) -> Self {
        Self {
            schedule: definition.schedule.key(),
            on: definition.enabled,
            since: now.as_second(),
            done: now.as_second(),
        }
    }

    pub fn since(&self) -> Timestamp {
        second(self.since)
    }

    /// A single time comes once, although it can lie ahead again after a move
    /// to another time zone.
    fn over(&self, definition: &Definition) -> bool {
        matches!(definition.schedule.rule, Rule::Once(_)) && self.done > self.since
    }

    /// The last time that is not handled yet.
    pub fn due(&self, definition: &Definition, now: Timestamp) -> Option<Timestamp> {
        if !definition.enabled || self.over(definition) {
            return None;
        }
        let done = second(self.done);
        definition.schedule.last(done, now, self.since())
    }
}

/// One automation's folder, locked against other commands and schedulers.
pub struct Locked {
    dir: Directory,
    name: String,
}

impl Locked {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn write(&self, file: &StateFile, bytes: &[u8]) -> Result<(), String> {
        let result = file.write(&self.dir, bytes);
        result.map_err(|e| failed(self.dir.path(), e))
    }

    pub fn mark(&self, marks: &Marks) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(marks).map_err(|e| e.to_string())?;
        self.write(&MARKS, &bytes)
    }
}

pub fn failed(path: &Path, e: io::Error) -> String {
    format!("{} · {e}", path.display())
}

fn file_name(name: &str) -> String {
    format!("{name}.toml")
}

fn file<'a>(name: &'a str) -> StateFile<'a> {
    StateFile {
        name,
        label: "Automation",
        limit: 256 * 1024,
    }
}

impl Store {
    pub fn user() -> Result<Self, String> {
        let config = config_dir().ok_or("No settings directory")?;
        let state = tasks::state_dir().map_err(|e| e.to_string())?;
        Ok(Self {
            config: config.join("automations"),
            state: state.join("automations"),
        })
    }

    /// Beside the project settings of the window.
    pub fn beside(stores: &Stores) -> Result<Self, String> {
        let (config, state) = stores.folders().ok_or("No settings or state directory")?;
        Ok(Self {
            config: config.join("automations"),
            state: state.join("automations"),
        })
    }

    #[cfg(test)]
    pub fn at(root: &Path) -> Self {
        Self {
            config: root.join("config/automations"),
            state: root.join("state/automations"),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.config.join(file_name(name))
    }

    /// In the order of their names.
    pub fn names(&self) -> Result<Vec<String>, String> {
        let entries = match fs::read_dir(&self.config) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(failed(&self.config, e)),
        };
        let mut names: Vec<_> = entries
            .flatten()
            .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".toml")?.to_owned()))
            .filter(|name| definition::check_name(name).is_ok())
            .collect();
        names.sort();
        Ok(names)
    }

    fn text(&self, name: &str) -> Result<Option<String>, String> {
        definition::check_name(name)?;
        let bytes = file(&file_name(name)).read(&self.config);
        let bytes = bytes.map_err(|e| failed(&self.path(name), e))?;
        bytes
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| format!("{} · Expected UTF-8", self.path(name).display()))
    }

    pub fn load(&self, name: &str) -> Result<Definition, String> {
        let missing = || format!("No automation named {name:?}. See slc auto list");
        let text = self.text(name)?.ok_or_else(missing)?;
        Definition::parse(name, &text).map_err(|e| format!("{} · {e}", self.path(name).display()))
    }

    pub fn list(&self) -> Result<Vec<Listed>, String> {
        let names = self.names()?;
        Ok(names
            .into_iter()
            .map(|name| {
                let loaded = self.load(&name);
                (name, loaded)
            })
            .collect())
    }

    /// `check` can refuse the result before it is written.
    pub fn create(&self, name: &str, changes: Changes, check: Check) -> Result<Definition, String> {
        self.write(name, changes, true, check)
    }

    pub fn change(&self, name: &str, changes: Changes, check: Check) -> Result<Definition, String> {
        self.write(name, changes, false, check)
    }

    /// Turned on, the schedule starts from `now`.
    pub fn switch(&self, name: &str, on: bool, now: Timestamp) -> Result<Definition, String> {
        let was = self.load(name)?.enabled;
        if was != on {
            let d = self.change(name, vec![("enabled", Some(on.into()))], &|_| Ok(()))?;
            self.restart(&d, now)?;
        }
        self.load(name)
    }

    fn write(
        &self,
        name: &str,
        changes: Changes,
        new: bool,
        check: Check,
    ) -> Result<Definition, String> {
        definition::check_name(name)?;
        let dir = Directory::config(&self.config).and_then(Directory::lock);
        let dir = dir.map_err(|e| failed(&self.config, e))?;
        let old = self.text(name)?;
        let text = match (old, new) {
            (None, true) => HEADING.to_owned(),
            (Some(text), false) => text,
            (Some(_), true) => {
                return Err(format!(
                    "{name} exists. Change it with slc auto edit {name}"
                ));
            }
            (None, false) => {
                return Err(format!("No automation named {name:?}. See slc auto list"));
            }
        };
        let mut doc: DocumentMut = text
            .parse()
            .map_err(|_| format!("{} is damaged. Repair it first", self.path(name).display()))?;
        definition::apply(&mut doc, changes);
        let text = doc.to_string();
        let definition = Definition::parse(name, &text)?;
        check(&definition)?;
        file(&file_name(name))
            .write(&dir, text.as_bytes())
            .map_err(|e| failed(&self.path(name), e))?;
        Ok(definition)
    }

    /// The state directory of the workbench.
    pub fn state(&self) -> &Path {
        self.state.parent().unwrap_or(&self.state)
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }

    pub fn lock(&self, name: &str) -> Result<Locked, String> {
        definition::check_name(name)?;
        let path = self.folder(name);
        let dir = Directory::private(&path).and_then(Directory::lock);
        let dir = dir.map_err(|e| failed(&path, e))?;
        Ok(Locked {
            dir,
            name: name.to_owned(),
        })
    }

    /// The marks as they were written.
    pub fn marked(&self, name: &str) -> Option<Marks> {
        let bytes = MARKS.read(&self.folder(name)).ok().flatten()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// A changed schedule, or one turned on again, starts from the moment of
    /// the change: a person may edit the file without a command.
    pub fn marks(&self, definition: &Definition, now: Timestamp) -> Marks {
        let mut marks = match self.marked(&definition.name) {
            Some(marks) if marks.schedule == definition.schedule.key() && marks.on => marks,
            _ => {
                // Not the time of its text, which a copy or a file with a new
                // name can have from long ago.
                let changed = self.path(&definition.name).metadata();
                let changed = changed.map_or(now, |m| second(m.ctime()));
                Marks::new(definition, changed.min(now))
            }
        };
        marks.on = definition.enabled;
        // A clock that ran ahead and was set back must not stop the schedule.
        marks.since = marks.since.min(now.as_second());
        marks.done = marks.done.min(now.as_second());
        marks
    }

    /// Start the schedule afresh at `now`.
    pub fn restart(&self, definition: &Definition, now: Timestamp) -> Result<(), String> {
        let dir = self.lock(&definition.name)?;
        dir.mark(&Marks::new(definition, now))
    }

    pub fn next(&self, definition: &Definition, now: Timestamp) -> Option<Timestamp> {
        if !definition.enabled {
            return None;
        }
        let marks = self.marks(definition, now);
        if marks.over(definition) {
            return None;
        }
        definition.schedule.next(now, marks.since())
    }

    /// Remove the definition and everything kept about it.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        let config = Directory::config(&self.config).and_then(Directory::lock);
        let _config = config.map_err(|e| failed(&self.config, e))?;
        // Held to the end, so that no scheduler starts it meanwhile.
        let _state = self.lock(name)?;
        if let Some(run) = self.runs(name)?.iter().find(|r| self.open(name, r.id)) {
            return Err(format!(
                "Run {} still has a session. End it with slc auto stop {name}",
                run.id
            ));
        }
        let path = self.path(name);
        fs::remove_file(&path).map_err(|e| failed(&path, e))?;
        let folder = self.folder(name);
        fs::remove_dir_all(&folder).map_err(|e| failed(&folder, e))
    }

    /// The next run as text, for a list.
    pub fn next_text(&self, definition: &Definition, now: Timestamp) -> String {
        match self.next(definition, now) {
            Some(next) => schedule::show(next),
            None if definition.enabled => "never".into(),
            None => "off".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use toml_edit::Value;

    const OK: Check = &|_| Ok(());

    fn changes() -> Changes {
        vec![
            ("folder", Some("/w".into())),
            ("agent", Some("claude".into())),
            ("every", Some("30m".into())),
        ]
    }

    #[test]
    fn a_definition_is_private_and_a_refused_change_leaves_it_alone() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(&temp.path().canonicalize().unwrap());
        assert_eq!(store.names().unwrap(), [""; 0]);
        store.create("night", changes(), OK).unwrap();
        let mode = store.path("night").metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(
            store
                .create("night", changes(), OK)
                .unwrap_err()
                .contains("exists")
        );
        assert!(store.change("day", vec![], OK).unwrap_err().contains("day"));
        let wrong = vec![("every", Some(Value::from("never")))];
        assert!(store.change("night", wrong, OK).is_err());
        let refused = store.change("night", vec![("every", Some("1h".into()))], &|_| {
            Err("no".into())
        });
        assert_eq!(refused.unwrap_err(), "no");
        assert_eq!(store.load("night").unwrap().schedule.key(), "every 30m");
        assert!(store.load("../night").is_err());
        fs::write(store.path("broken"), "x").unwrap();
        fs::set_permissions(store.path("broken"), fs::Permissions::from_mode(0o600)).unwrap();
        let list = store.list().unwrap();
        assert!(list[0].1.is_err() && list[1].1.is_ok());
        store.remove("night").unwrap();
        assert_eq!(store.names().unwrap(), ["broken"]);
        assert!(!store.folder("night").exists());
    }

    #[test]
    fn times_count_from_the_last_change_of_the_schedule() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(&temp.path().canonicalize().unwrap());
        let night = store.create("night", changes(), OK).unwrap();
        let start = Timestamp::now().as_second();
        let now = |minutes: i64| second(start + minutes * 60);
        store.restart(&night, now(0)).unwrap();
        assert_eq!(store.next(&night, now(10)), Some(now(30)));
        // Another prompt changes nothing.
        let night = store
            .change("night", vec![("prompt", Some("x".into()))], OK)
            .unwrap();
        assert_eq!(store.next(&night, now(40)), Some(now(60)));
        // A file changed by hand counts from its own time.
        let night = store
            .change("night", vec![("every", Some("1h".into()))], OK)
            .unwrap();
        let since = store.marks(&night, now(500)).since().as_second();
        assert!((start..start + 60).contains(&since));
        let off = store
            .change("night", vec![("enabled", Some(false.into()))], OK)
            .unwrap();
        assert_eq!(store.next(&off, now(0)), None);
        store.restart(&off, now(0)).unwrap();
        let on = store.change("night", vec![("enabled", None)], OK).unwrap();
        assert!(store.marks(&on, now(0)).on);
        // A clock that was ahead.
        store.restart(&on, now(1000)).unwrap();
        assert_eq!(store.marks(&on, now(0)).done, now(0).as_second());
    }
}
