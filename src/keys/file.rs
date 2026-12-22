//! `keys.json` in the settings folder: the keys the user chose, by command.
//! What cannot be used is named and leaves that command with its defaults.
use super::{Binding, Chosen, Problem, Shortcut, all};
use crate::{
    config_dir,
    state_file::{Directory, StateFile},
};
use serde_json::{Map, Value};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const FILE: StateFile = StateFile {
    name: "keys.json",
    label: "Keys",
    limit: 256 * 1024,
};

/// The new keys of a command, or None for its defaults.
pub type Change = (&'static str, Option<Vec<Binding>>);

fn read(dir: &Path) -> Result<Option<String>, String> {
    let failed = |e: io::Error| format!("Cannot read slc/{} · {e}", FILE.name);
    let file = match File::open(dir.join(FILE.name)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(e)),
    };
    let mut text = String::new();
    file.take(FILE.limit + 1)
        .read_to_string(&mut text)
        .map_err(failed)?;
    if text.len() as u64 > FILE.limit {
        return Err(format!("slc/{} is too large", FILE.name));
    }
    Ok(Some(text))
}

fn parse(text: &str) -> Result<Map<String, Value>, String> {
    serde_json::from_str(text).map_err(|e| format!("slc/{} · {e}", FILE.name))
}

/// The keys of one command in the file.
fn bindings(of: &Shortcut, value: &Value) -> Result<Vec<Binding>, String> {
    let texts: Vec<&str> = match value {
        Value::String(one) => vec![one],
        Value::Array(all) => all
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()
            .ok_or("Expected keys such as \"Ctrl+W\"")?,
        _ => return Err("Expected a key such as \"Ctrl+W\", or a list of keys".into()),
    };
    let mut keys: Vec<Binding> = vec![];
    for text in texts {
        let binding = Binding::parse(text)?;
        if of.fixed().any(|b| b.same(&binding)) || keys.iter().any(|b| b.same(&binding)) {
            continue;
        }
        if let Some(why) = binding.refused(of.place) {
            return Err(why);
        }
        keys.push(of.prepared(binding));
    }
    Ok(keys)
}

impl Shortcut {
    /// A held key repeats a command only where its own keys do.
    pub(super) fn prepared(&self, binding: Binding) -> Binding {
        let own = self.bindings;
        let once = own.is_empty() || own.iter().any(|b| b.once);
        Binding { once, ..binding }
    }
}

pub(super) fn resolve(map: &Map<String, Value>) -> Chosen {
    let table: Vec<_> = all().collect();
    let mut chosen = Chosen::default();
    let mut say = |id: &str, why: &str| {
        let (id, why) = (crate::clean(id), crate::clean(why));
        chosen.problems.push(Problem { id, why });
    };
    for id in map.keys() {
        if !table.iter().any(|s| s.id == id) {
            say(id, "There is no such command");
        }
    }
    for shortcut in &table {
        let Some(value) = map.get(shortcut.id) else {
            continue;
        };
        match bindings(shortcut, value) {
            Ok(keys) => _ = chosen.keys.insert(shortcut.id, keys),
            Err(why) => say(shortcut.id, &why),
        }
    }
    // The defaults have no conflicts, so this ends when no entry has one.
    while let Some((loser, why)) = conflict(&table, &chosen) {
        chosen.keys.remove(loser);
        let id = loser.into();
        chosen.problems.push(Problem { id, why });
    }
    chosen
}

/// An entry of the file whose key another command of the place has. Of two
/// entries the later one gives way.
fn conflict(table: &[Shortcut], chosen: &Chosen) -> Option<(&'static str, String)> {
    for (i, one) in table.iter().enumerate() {
        for other in &table[i + 1..] {
            if !one.place.shares(other.place) {
                continue;
            }
            let theirs = other.under(chosen);
            let own = one.under(chosen);
            // Several may hear Esc or Enter, each in its own state.
            let mut own = own.iter().filter(|b| !b.is_fixed());
            let Some(shared) = own.find(|b| theirs.iter().any(|t| t.same(b))) else {
                continue;
            };
            let (loser, winner) = if chosen.keys.contains_key(other.id) {
                (other, one)
            } else if chosen.keys.contains_key(one.id) {
                (one, other)
            } else {
                continue;
            };
            return Some((loser.id, format!("{shared} is already {}", winner.id)));
        }
    }
    None
}

/// Read the file. A window starts with whatever of it can be used.
pub fn load() -> Chosen {
    config_dir().map_or_else(Chosen::default, |dir| load_from(&dir))
}

pub(super) fn load_from(dir: &Path) -> Chosen {
    match read(dir).and_then(|text| text.map_or(Ok(Map::new()), |t| parse(&t))) {
        Ok(map) => resolve(&map),
        Err(problem) => Chosen {
            problems: vec![Problem {
                id: String::new(),
                why: crate::clean(&problem),
            }],
            ..Chosen::default()
        },
    }
}

fn change(
    dir: Option<&Path>,
    edit: impl FnOnce(&mut Map<String, Value>),
    broken: bool,
) -> Result<Chosen, String> {
    let dir = dir.ok_or("No settings directory")?;
    let failed = |e: io::Error| format!("Cannot save keys · {e}");
    let dir = Directory::config(dir)
        .and_then(Directory::lock)
        .map_err(failed)?;
    let read = read(dir.path()).and_then(|text| text.map_or(Ok(Map::new()), |t| parse(&t)));
    let mut map = match read {
        Ok(map) => map,
        Err(_) if broken => Map::new(),
        Err(problem) => return Err(problem),
    };
    edit(&mut map);
    let text = serde_json::to_string_pretty(&map).map_err(|e| failed(e.into()))?;
    FILE.write(&dir, (text + "\n").as_bytes()).map_err(failed)?;
    Ok(resolve(&map))
}

/// Change these commands and keep the other entries, also those another window
/// or an editor wrote.
pub(super) fn save(dir: Option<&Path>, changes: Vec<Change>) -> Result<Chosen, String> {
    let edit = |map: &mut Map<String, Value>| {
        for (id, keys) in changes {
            match keys {
                None => _ = map.remove(id),
                Some(keys) => {
                    let keys = keys.iter().map(|b| b.to_string().into()).collect();
                    map.insert(id.into(), Value::Array(keys));
                }
            }
        }
    };
    change(dir, edit, false)
}

/// Every command back to its defaults, also from a file that cannot be read.
pub(super) fn reset(dir: Option<&Path>) -> Result<Chosen, String> {
    change(dir, Map::clear, true)
}
