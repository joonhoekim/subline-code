//! One automation as the user wrote it: a TOML file that a person can read
//! and change. An edit touches only the keys it names, so comments stay.
use super::{
    runs::Run,
    schedule::{self, Schedule},
};
use crate::agent_command;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Value};

pub const HEADING: &str = "\
# An automation of slc. Change it here or with slc auto edit.
# slc auto --help explains the keys, which are named like the options.
";

/// Minutes, unless the file says otherwise.
const LIMIT: i64 = 2 * 60;
const LATE: i64 = 60;
/// Runs at once with `overlap = "parallel"`.
const MOST: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Program {
    Agent(String),
    Command(Vec<String>),
}

/// What to do when the last run is still going.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Overlap {
    Skip,
    Parallel,
    Replace,
}

impl Overlap {
    const ALL: [(Self, &str); 3] = [
        (Self::Skip, "skip"),
        (Self::Parallel, "parallel"),
        (Self::Replace, "replace"),
    ];

    pub fn word(self) -> &'static str {
        Self::ALL.iter().find(|(o, _)| *o == self).unwrap().1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub name: String,
    pub folder: PathBuf,
    /// Each run gets a worktree of its own.
    pub fresh: bool,
    pub base: Option<String>,
    pub program: Program,
    pub prompt: String,
    pub schedule: Schedule,
    pub enabled: bool,
    pub overlap: Overlap,
    /// How many runs may go on at once where they may overlap.
    pub most: usize,
    /// Minutes a run may take.
    pub limit: i64,
    /// Minutes after which a missed run is not made up for.
    pub late: i64,
    /// A shell command that succeeds when the run is needed.
    pub check: Option<String>,
}

/// New values by key. None removes the key.
pub type Changes = Vec<(&'static str, Option<Value>)>;

pub fn apply(doc: &mut DocumentMut, changes: Changes) {
    for (key, value) in changes {
        match value {
            Some(value) => {
                // Replaced in place, which keeps the comment behind a value.
                match doc.get_mut(key).and_then(Item::as_value_mut) {
                    Some(old) => {
                        let decor = old.decor().clone();
                        *old = value;
                        *old.decor_mut() = decor;
                    }
                    None => {
                        doc.insert(key, Item::Value(value));
                    }
                }
            }
            None => {
                doc.remove(key);
            }
        }
    }
}

/// Letters of any language, because the name is for a person. It is also a
/// file name and part of a session's name.
pub fn check_name(name: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    if name.is_empty() || name.len() > 60 || name.starts_with('-') || !name.chars().all(allowed) {
        return Err(format!(
            "Cannot use {name:?} as a name. Use letters, digits, - and _, up to 60 bytes"
        ));
    }
    Ok(())
}

struct Reader(DocumentMut);

impl Reader {
    fn take(&mut self, key: &str) -> Option<Item> {
        self.0.remove(key)
    }

    fn text(&mut self, key: &str) -> Result<Option<String>, String> {
        let Some(item) = self.take(key) else {
            return Ok(None);
        };
        let text = item
            .as_str()
            .ok_or_else(|| format!("{key} · Expected a text"))?;
        if text.contains('\0') {
            return Err(format!("{key} · Unexpected control character"));
        }
        Ok(Some(text.to_owned()).filter(|s| !s.trim().is_empty()))
    }

    fn minutes(&mut self, key: &str, default: i64) -> Result<i64, String> {
        match self.text(key)? {
            None => Ok(default),
            Some(text) => schedule::minutes(&text).map_err(|e| format!("{key} · {e}")),
        }
    }

    fn words(&mut self, key: &str) -> Result<Option<Vec<String>>, String> {
        let Some(item) = self.take(key) else {
            return Ok(None);
        };
        let words = item.as_array().and_then(|list| {
            let words = list.iter().map(|w| w.as_str().map(str::to_owned));
            words.collect::<Option<Vec<_>>>()
        });
        words
            .filter(|w| w.first().is_some_and(|p| !p.is_empty()))
            .filter(|w| !w.iter().any(|s| s.contains('\0')))
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "{key} · Expected a program and its arguments, such as [\"make\", \"test\"]"
                )
            })
    }

    fn schedule(&mut self) -> Result<Schedule, String> {
        let cron = self.text("cron")?;
        let every = self.text("every")?;
        let at = self.text("at")?;
        let zone = self.text("timezone")?;
        let (key, rule) = match (cron, every, at) {
            (Some(text), None, None) => ("cron", Schedule::cron(&text)),
            (None, Some(text), None) => ("every", Schedule::every(&text)),
            (None, None, Some(text)) => ("at", Schedule::once(&text)),
            _ => return Err("Give one schedule: cron, every or at".into()),
        };
        let rule = rule.map_err(|e| format!("{key} · {e}"))?;
        Schedule::new(rule, zone).map_err(|e| format!("timezone · {e}"))
    }
}

impl Definition {
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
            let line = e.span().map(|s| text[..s.start].lines().count().max(1));
            let line = line.map_or(String::new(), |n| format!("Line {n} · "));
            format!("{line}{}", e.message().replace('\n', " "))
        })?;
        let mut from = Reader(doc);
        let folder = PathBuf::from(from.text("folder")?.ok_or("folder · Missing")?);
        if !folder.is_absolute() {
            return Err("folder · Expected an absolute path".into());
        }
        let fresh = match from.text("worktree")?.as_deref() {
            None => false,
            Some("new") => true,
            Some(_) => return Err("worktree · The only choice is \"new\"".into()),
        };
        let base = from.text("base")?;
        if base.is_some() && !fresh {
            return Err("base · Goes with worktree = \"new\"".into());
        }
        let prompt = from.text("prompt")?.unwrap_or_default();
        let program = match (from.text("agent")?, from.words("command")?) {
            (Some(agent), None) => {
                agent_command::check(&agent, &prompt)?;
                Program::Agent(agent)
            }
            (None, Some(words)) if prompt.is_empty() => Program::Command(words),
            (None, Some(_)) => {
                return Err("prompt · Goes with agent. Put it in the command's arguments".into());
            }
            _ => return Err("Give either agent or command".into()),
        };
        let schedule = from.schedule()?;
        let enabled = match from.take("enabled") {
            None => true,
            Some(item) => item.as_bool().ok_or("enabled · Expected true or false")?,
        };
        let overlap = match from.text("overlap")? {
            None => Overlap::Skip,
            Some(word) => Overlap::ALL
                .iter()
                .find(|(_, w)| *w == word)
                .map(|(o, _)| *o)
                .ok_or("overlap · Use skip, parallel or replace")?,
        };
        let most = match from.take("max_parallel") {
            None => MOST,
            Some(item) => {
                let count = item.as_integer().and_then(|n| usize::try_from(n).ok());
                let count = count.filter(|n| *n > 0);
                count.ok_or("max_parallel · Expected a whole number from 1")?
            }
        };
        let limit = from.minutes("limit", LIMIT)?;
        let late = from.minutes("late", LATE)?;
        let check = from.text("check")?;
        // A misspelt key must not silently change what a run does.
        if let Some((key, _)) = from.0.iter().next() {
            return Err(format!("{} · Unknown key", crate::sessions::clean(key)));
        }
        Ok(Self {
            name: name.to_owned(),
            folder,
            fresh,
            base,
            program,
            prompt,
            schedule,
            enabled,
            overlap,
            most,
            limit,
            late,
            check,
        })
    }

    /// Why no run may start beside the ones that are going.
    pub fn full(&self, runs: &[Run]) -> Option<String> {
        let going: Vec<_> = runs.iter().filter(|r| r.outcome.going()).collect();
        let last = going.last()?;
        match self.overlap {
            Overlap::Skip => Some(format!("Run {} was still going", last.id)),
            Overlap::Parallel if going.len() >= self.most => Some(format!(
                "{} runs were still going, and max_parallel is {}",
                going.len(),
                self.most
            )),
            _ => None,
        }
    }

    /// What runs, in a few words.
    pub fn summary(&self) -> String {
        match &self.program {
            Program::Agent(name) => name.clone(),
            Program::Command(words) => words.join(" "),
        }
    }

    pub fn json(&self, file: &Path) -> Json {
        let (agent, command) = match &self.program {
            Program::Agent(name) => (Some(name), None),
            Program::Command(words) => (None, Some(words)),
        };
        json!({
            "name": self.name,
            "file": file.to_string_lossy(),
            "folder": self.folder.to_string_lossy(),
            "worktree": self.fresh.then_some("new"),
            "base": self.base,
            "agent": agent,
            "command": command,
            "prompt": self.prompt,
            "schedule": self.schedule.key(),
            "timezone": self.schedule.zone,
            "enabled": self.enabled,
            "overlap": self.overlap.word(),
            "max_parallel": self.most,
            "limit_minutes": self.limit,
            "late_minutes": self.late,
            "check": self.check,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = "folder = \"/w\"\nagent = \"claude\"\nevery = \"30m\"\n";

    #[test]
    fn a_short_file_has_defaults_and_a_wrong_one_says_where() {
        let d = Definition::parse("n", SMALL).unwrap();
        assert!(d.enabled && !d.fresh && d.check.is_none());
        assert_eq!((d.overlap, d.limit, d.late), (Overlap::Skip, 120, 60));
        assert_eq!(d.most, 4);
        for (more, expected) in [
            ("cron = \"0 9 * * *\"", "one schedule"),
            ("command = [\"make\"]", "agent or command"),
            ("limits = \"1h\"", "limits · Unknown"),
            ("limit = 3", "limit · "),
            ("limit = \"soon\"", "limit · "),
            ("overlap = \"queue\"", "overlap · "),
            ("max_parallel = 0", "max_parallel · "),
            ("max_parallel = -1", "max_parallel · "),
            ("max_parallel = \"4\"", "max_parallel · "),
            ("worktree = \"old\"", "worktree · "),
            ("base = \"main\"", "base · "),
            ("enabled = \"yes\"", "enabled · "),
            ("timezone = \"Nowhere\"", "timezone · "),
            ("x = = 1", "Line 4 · "),
        ] {
            let error = Definition::parse("n", &format!("{SMALL}{more}\n")).unwrap_err();
            assert!(error.contains(expected), "{more}: {error}");
        }
        let command = "folder = \"/w\"\nat = \"2030-01-01 09:00\"\ncommand = ";
        assert!(Definition::parse("n", &format!("{command}[\"make\", \"-k\"]")).is_ok());
        for wrong in ["[]", "\"make\"", "[1]", "[\"make\"]\nprompt = \"x\""] {
            assert!(Definition::parse("n", &format!("{command}{wrong}")).is_err());
        }
        let unknown = SMALL.replace("claude", "nobody");
        assert!(
            Definition::parse("n", &unknown)
                .unwrap_err()
                .contains("nobody")
        );
        let relative = SMALL.replace("/w", "w");
        assert!(Definition::parse("n", &relative).is_err());
    }

    #[test]
    fn an_edit_keeps_comments_and_a_long_prompt_reads_as_lines() {
        let text = format!("# mine\n{}", SMALL.replace("30m\"", "30m\" # often"));
        let mut doc: DocumentMut = text.parse().unwrap();
        let changes = vec![
            ("every", Some(Value::from("1h"))),
            (
                "prompt",
                Some(Value::from("Read the log.\nThen \"fix\" it.\n")),
            ),
            ("agent", Some(Value::from("codex"))),
        ];
        apply(&mut doc, changes);
        let text = doc.to_string();
        assert!(
            text.starts_with("# mine\n") && text.contains("\"1h\" # often"),
            "{text}"
        );
        assert!(text.contains("Read the log.\nThen"), "{text}");
        let d = Definition::parse("n", &text).unwrap();
        assert_eq!(d.prompt, "Read the log.\nThen \"fix\" it.\n");
        apply(&mut doc, vec![("prompt", None)]);
        assert_eq!(Definition::parse("n", &doc.to_string()).unwrap().prompt, "");
    }

    #[test]
    fn a_name_is_one_file_and_one_word() {
        for name in ["nightly", "a_1-b", "야간-점검"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        let long = "x".repeat(61);
        for name in ["", ".", "a/b", "-x", "a b", "a.b", "a\nb", &long] {
            assert!(check_name(name).is_err(), "{name:?}");
        }
    }
}
