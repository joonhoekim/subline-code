//! One TOML file of settings. An edit changes only the value it names, so
//! comments and keys of a newer version stay.
use super::{
    agents, instructions,
    keys::{self, Key, Kind, Value},
};
use crate::{
    agents::options::Options,
    instructions::{Instruction, TABLE as INSTRUCTIONS},
    state_file::Directory,
};
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read, Write},
    ops::Range,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use toml_edit::{Array, Document, DocumentMut, Item, TableLike, TomlError};

const LIMIT: u64 = 256 * 1024;

/// Something in a file that cannot be used.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    pub key: Option<String>,
    pub message: String,
}

impl Problem {
    /// The same without the folder, for a small window.
    pub fn short(&self) -> String {
        let name = self.file.as_deref().and_then(Path::file_name);
        let file = name.map(PathBuf::from);
        Self {
            file,
            ..self.clone()
        }
        .to_string()
    }

    pub fn general(message: String) -> Self {
        Self {
            file: None,
            line: None,
            key: None,
            message,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}", file.display())?;
            if let Some(line) = self.line {
                write!(f, ":{line}")?;
            }
            f.write_str(" · ")?;
        }
        if let Some(key) = &self.key {
            write!(f, "{key} · ")?;
        }
        f.write_str(&self.message)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Contents {
    pub values: BTreeMap<&'static str, Value>,
    /// The options of agents by the agent's name.
    pub agents: BTreeMap<String, Options>,
    /// What agents are told, by the kind of work.
    pub instructions: BTreeMap<String, Instruction>,
    pub problems: Vec<Problem>,
    pub unknown: Vec<Problem>,
}

/// None when there is no such file. A link is refused, because the file in a
/// repository could point an error message at something private.
pub fn read(path: &Path) -> Result<Option<String>, String> {
    let failed = |e: io::Error| format!("{} · {e}", path.display());
    let file = match fs::File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(nix::libc::ELOOP) => {
            return Err(format!("{} · Expected a file, not a link", path.display()));
        }
        Err(e) => return Err(failed(e)),
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(format!("{} · Expected a regular file", path.display()));
    }
    let mut bytes = vec![];
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > LIMIT {
        return Err(format!("{} · File too large", path.display()));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{} · Expected UTF-8 text", path.display()))
}

/// Readers see the old contents or the new ones. The mode stays.
pub fn replace(dir: &Directory, path: &Path, text: &str) -> Result<(), String> {
    let write = || -> io::Result<()> {
        let shared = path.file_name().is_some_and(|n| n == super::SHARED);
        let mode = match path.symlink_metadata() {
            Ok(old) if old.is_file() => old.permissions().mode() & 0o777,
            Ok(_) => return Err(io::Error::other("Expected a regular file")),
            Err(_) if shared => 0o644,
            Err(_) => 0o600,
        };
        // The directory was resolved when it was opened, the path may not be.
        let path = dir.path().join(path.file_name().unwrap_or_default());
        let mut temp = tempfile::NamedTempFile::new_in(dir.path())?;
        temp.write_all(text.as_bytes())?;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("{} · {e}", path.display()))
}

fn line(text: &str, span: Option<Range<usize>>) -> Option<usize> {
    let at = span?.start.min(text.len());
    Some(
        text.as_bytes()[..at]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1,
    )
}

fn syntax(path: &Path, text: &str, error: &TomlError) -> Problem {
    Problem {
        file: Some(path.to_owned()),
        line: line(text, error.span()),
        key: None,
        message: error.message().trim().replace('\n', " "),
    }
}

impl Contents {
    pub fn load(path: &Path, shared: bool) -> Self {
        match read(path) {
            Ok(Some(text)) => Self::parse(path, &text, shared),
            Ok(None) => Self::default(),
            Err(message) => Self {
                problems: vec![Problem::general(message)],
                ..Self::default()
            },
        }
    }

    pub fn parse(path: &Path, text: &str, shared: bool) -> Self {
        let mut contents = Self::default();
        let document = match Document::parse(text) {
            Ok(document) => document,
            Err(error) => {
                contents.problems.push(syntax(path, text, &error));
                return contents;
            }
        };
        for (name, item) in document.as_table().iter() {
            let at = document
                .as_table()
                .key(name)
                .and_then(|key| key.span())
                .or(item.span());
            let problem = |span: Option<Range<usize>>, name: &str, message: String| Problem {
                file: Some(path.to_owned()),
                line: line(text, span),
                key: Some(name.to_owned()),
                message,
            };
            // Quick commands are read where they are listed.
            if name == "quick" {
                continue;
            }
            if name == agents::TABLE {
                for (key, item) in item.as_table_like().into_iter().flat_map(|t| t.iter()) {
                    let (options, wrong) = agents::read(item, shared);
                    for (option, span, message) in wrong {
                        let name = format!("{name}.{key}{option}");
                        contents.problems.push(problem(span, &name, message));
                    }
                    contents.agents.insert(key.to_owned(), options);
                }
                if item.as_table_like().is_none() {
                    let message = "Expected table".into();
                    contents.problems.push(problem(at, name, message));
                }
                continue;
            }
            if name == INSTRUCTIONS {
                for (key, item) in item.as_table_like().into_iter().flat_map(|t| t.iter()) {
                    let (found, wrong) = instructions::read(key, item, shared);
                    for (option, span, message) in wrong {
                        let name = format!("{name}.{key}{option}");
                        contents.problems.push(problem(span, &name, message));
                    }
                    contents.instructions.insert(key.to_owned(), found);
                }
                if item.as_table_like().is_none() {
                    let message = "Expected table".into();
                    contents.problems.push(problem(at, name, message));
                }
                continue;
            }
            let Some(key) = keys::find(name) else {
                let note = "Unknown key, kept as it is".into();
                contents.unknown.push(problem(at, name, note));
                continue;
            };
            // One bad variable does not take the others with it.
            if key.kind == Kind::Table
                && let Some(table) = item.as_table_like()
            {
                let mut good = BTreeMap::new();
                for (name, item) in table.iter() {
                    let result = plain(item).ok_or("Expected text in quotes".to_owned());
                    match result.and_then(|v| keys::variable(name, &v).map(|()| v)) {
                        Ok(value) => drop(good.insert(name.to_owned(), value)),
                        Err(e) => {
                            let span = table.key(name).and_then(|k| k.span()).or(item.span());
                            let name = format!("env.{name}");
                            contents.problems.push(problem(span, &name, e));
                        }
                    }
                }
                contents.values.insert(key.name, Value::Table(good));
                continue;
            }
            let value = value(key, item)
                .ok_or_else(|| format!("Expected {}", key.kind.name()))
                .and_then(|v| keys::check(key, &v, shared).map(|()| v));
            match value {
                Ok(value) => drop(contents.values.insert(key.name, value)),
                Err(e) => contents.problems.push(problem(at, name, e)),
            }
        }
        contents
    }
}

pub(super) fn plain(item: &Item) -> Option<String> {
    item.as_str()
        .map(str::to_owned)
        .or_else(|| item.as_integer().map(|n| n.to_string()))
        .or_else(|| item.as_bool().map(|b| b.to_string()))
}

fn value(key: &Key, item: &Item) -> Option<Value> {
    Some(match key.kind {
        Kind::Text | Kind::Folder | Kind::Command => Value::Text(item.as_str()?.to_owned()),
        Kind::Number => Value::Number(item.as_integer()?.try_into().ok()?),
        Kind::Switch => Value::Switch(item.as_bool()?),
        Kind::List => Value::List(
            item.as_array()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
        ),
        Kind::Table => return None,
    })
}

pub(super) fn put(table: &mut dyn TableLike, name: &str, value: Value) {
    let mut new: toml_edit::Value = match value {
        Value::Text(text) => text.into(),
        Value::List(list) => list.into_iter().collect::<Array>().into(),
        Value::Number(n) => i64::try_from(n).unwrap_or(i64::MAX).into(),
        Value::Switch(on) => on.into(),
        Value::Table(_) => return,
    };
    // Keep a comment that follows the old value.
    if let Some(old) = table.get(name).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    match table.get_mut(name) {
        Some(item) => *item = Item::Value(new),
        None => drop(table.insert(name, Item::Value(new))),
    }
}

/// A file to change. One with a mistake is for the user to correct.
fn open(path: &Path, text: &str) -> Result<DocumentMut, String> {
    text.parse().map_err(|e| {
        let problem = syntax(path, text, &e);
        format!("{problem}. Correct the file first")
    })
}

fn written(document: &DocumentMut) -> Result<String, String> {
    let new = document.to_string();
    if new.len() as u64 > LIMIT {
        return Err("The value is too large".into());
    }
    Ok(new)
}

/// Store the options of an agent. What they do not name leaves the file.
pub fn edit_agent(
    path: &Path,
    text: &str,
    shared: bool,
    agent: &str,
    options: &Options,
) -> Result<String, String> {
    let mut document = open(path, text)?;
    agents::write(document.as_table_mut(), shared, agent, options)
        .map_err(|e| format!("{} · {e}", path.display()))?;
    written(&document)
}

/// Store what agents are told for one kind of work.
pub fn edit_instruction(
    path: &Path,
    text: &str,
    id: &str,
    new: &Instruction,
) -> Result<String, String> {
    let mut document = open(path, text)?;
    instructions::write(document.as_table_mut(), id, new)
        .map_err(|e| format!("{} · {e}", path.display()))?;
    written(&document)
}

pub fn edit(
    path: &Path,
    text: &str,
    shared: bool,
    name: &str,
    value: Option<Value>,
) -> Result<String, String> {
    let mut document = open(path, text)?;
    if let Some(variable) = name.strip_prefix("env.") {
        if document.get("env").is_none() {
            if value.is_none() {
                return Ok(text.to_owned());
            }
            document.insert("env", toml_edit::table());
        }
        let table = document
            .get_mut("env")
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| format!("{} · env · Expected table", path.display()))?;
        match value {
            Some(Value::Text(value)) => {
                keys::variable(variable, &value)?;
                put(table, variable, Value::Text(value));
            }
            Some(_) => return Err("Expected text".into()),
            None => drop(table.remove(variable)),
        }
    } else {
        let key = keys::find(name).ok_or_else(|| unknown(name))?;
        match value {
            Some(value) => {
                keys::check(key, &value, shared)?;
                put(document.as_table_mut(), name, value);
            }
            None => drop(document.remove(name)),
        }
    }
    written(&document)
}

pub fn unknown(name: &str) -> String {
    let names: Vec<_> = keys::KEYS.iter().map(|k| k.name).collect();
    format!("Unknown setting {name:?}. Use one of {}", names.join(", "))
}
