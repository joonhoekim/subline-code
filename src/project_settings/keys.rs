//! What a project can set. The command line, the page and the errors read this
//! one table.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Folder,
    Command,
    List,
    Number,
    Switch,
    Table,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Folder => "folder",
            Self::Command => "command",
            Self::List => "list",
            Self::Number => "number",
            Self::Switch => "true or false",
            Self::Table => "table",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Key {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub description: &'static str,
    /// What applies while nobody sets it, for a person to read.
    pub default: &'static str,
    /// A line for the file.
    pub example: &'static str,
}

pub const WORKTREES: &str = "../{project}-{branch}";
pub const COPY_LIMIT_MB: u64 = 1024;

pub const KEYS: &[Key] = &[
    Key {
        name: "base",
        label: "Base branch",
        kind: Kind::Text,
        description: "Commit, branch or tag where a new branch starts.",
        default: "HEAD",
        example: "base = \"main\"",
    },
    Key {
        name: "worktrees",
        label: "Worktree folder",
        kind: Kind::Folder,
        description: "Folder for a new worktree, relative to the main checkout. {project} is the name of its folder and {branch} the branch with - for /.",
        default: WORKTREES,
        example: "worktrees = \"../{project}-{branch}\"",
    },
    Key {
        name: "copy",
        label: "Copy files",
        kind: Kind::List,
        description: "Ignored files to copy from the main checkout into a new worktree, as .gitignore patterns.",
        default: "none",
        example: "copy = [\".env\", \"config/*.local\"]",
    },
    Key {
        name: "copy_limit_mb",
        label: "Copy limit (MB)",
        kind: Kind::Number,
        description: "Ask before copying more than this many megabytes.",
        default: "1024",
        example: "copy_limit_mb = 1024",
    },
    Key {
        name: "setup",
        label: "Setup command",
        kind: Kind::Command,
        description: "Shell commands to run in a new worktree. They stop at the first that fails.",
        default: "none",
        example: "setup = \"npm ci\"",
    },
    Key {
        name: "wait_for_setup",
        label: "Agent waits for setup",
        kind: Kind::Switch,
        description: "Start an agent after the setup command succeeded. With false it starts beside it.",
        default: "true",
        example: "wait_for_setup = true",
    },
    Key {
        name: "archive",
        label: "Archive command",
        kind: Kind::Command,
        description: "Shell commands to run in a worktree before it is removed.",
        default: "none",
        example: "archive = \"docker compose down\"",
    },
    Key {
        name: "env",
        label: "Environment",
        kind: Kind::Table,
        description: "Variables for the sessions slc starts in this project.",
        default: "none",
        example: "env = { PORT = \"3000\" }",
    },
];

pub fn find(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|key| key.name == name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    List(Vec<String>),
    Number(u64),
    Switch(bool),
    Table(BTreeMap<String, String>),
}

impl Value {
    /// Read what a person typed. A list takes one item from each word.
    pub fn parse(kind: Kind, words: &[String]) -> Result<Self, String> {
        let one = || match words {
            [word] => Ok(word.as_str()),
            _ => Err("Expected one value".to_owned()),
        };
        Ok(match kind {
            Kind::Text | Kind::Folder | Kind::Command => Self::Text(one()?.to_owned()),
            Kind::List => Self::List(words.to_vec()),
            Kind::Number => Self::Number(
                one()?
                    .parse()
                    .map_err(|_| "Expected a whole number".to_owned())?,
            ),
            Kind::Switch => match one()? {
                "true" => Self::Switch(true),
                "false" => Self::Switch(false),
                _ => return Err("Expected true or false".into()),
            },
            Kind::Table => return Err("Set one variable at a time, such as env.PORT".into()),
        })
    }

    pub fn display(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::List(list) => list.join(", "),
            Self::Number(n) => n.to_string(),
            Self::Switch(on) => on.to_string(),
            Self::Table(table) => {
                let lines: Vec<_> = table.iter().map(|(k, v)| format!("{k}={v}")).collect();
                lines.join("\n")
            }
        }
    }

    pub fn json(&self) -> serde_json::Value {
        match self {
            Self::Text(text) => text.as_str().into(),
            Self::List(list) => list.as_slice().into(),
            Self::Number(n) => (*n).into(),
            Self::Switch(on) => (*on).into(),
            Self::Table(table) => table.iter().map(|(k, v)| (k.clone(), v.as_str())).collect(),
        }
    }
}

/// Characters nobody sees in a text they are asked to approve.
pub fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// Refuse a value that cannot work, or that a person approving it could not
/// see as it is.
pub fn check(key: &Key, value: &Value, shared: bool) -> Result<(), String> {
    match (key.kind, value) {
        (Kind::Text, Value::Text(text)) => {
            if text.starts_with('-') || text.chars().any(char::is_control) {
                return Err("Expected a commit, branch or tag".into());
            }
        }
        (Kind::Folder, Value::Text(text)) => folder(text, shared)?,
        (Kind::Command, Value::Text(text)) => {
            let odd = |c: char| hidden(c) || c.is_control() && !matches!(c, '\n' | '\t');
            if text.chars().any(odd) {
                return Err("A command cannot contain hidden or control characters".into());
            }
        }
        (Kind::List, Value::List(list)) => {
            for pattern in list {
                pattern_ok(pattern)?;
            }
        }
        (Kind::Table, Value::Table(table)) => {
            for (name, value) in table {
                variable(name, value)?;
            }
        }
        (Kind::Number, Value::Number(_)) | (Kind::Switch, Value::Switch(_)) => {}
        _ => return Err(format!("Expected {}", key.kind.name())),
    }
    Ok(())
}

fn folder(text: &str, shared: bool) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    if text.chars().any(char::is_control) {
        return Err("Expected a folder on one line".into());
    }
    if !text.contains("{branch}") {
        return Err("Include {branch} so that each worktree gets its own folder".into());
    }
    let plain = text.replace("{branch}", "").replace("{project}", "");
    if plain.contains(['{', '}']) {
        return Err("Unknown placeholder. Use {project} and {branch}".into());
    }
    // A checkout can hold programs. A repository must not choose to put them
    // in a folder that something else reads.
    if shared {
        let inside = text.strip_prefix("../").unwrap_or(text);
        if inside.starts_with(['/', '~']) || inside.split('/').any(|part| part == "..") {
            return Err("In a shared file the folder stays beside or inside the project".into());
        }
    }
    Ok(())
}

fn pattern_ok(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() || pattern.chars().any(char::is_control) {
        return Err("Expected a file pattern on one line".into());
    }
    if pattern.split('/').any(|part| part == "..") || pattern.starts_with('~') {
        return Err(format!("{pattern} leaves the repository"));
    }
    Ok(())
}

/// Whether a session can get this variable.
pub fn variable(name: &str, value: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !first || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("{name:?} is not a variable name"));
    }
    if name.starts_with("SUBLINE_") {
        return Err(format!("{name} belongs to the terminal"));
    }
    if value
        .chars()
        .any(|c| hidden(c) || c.is_control() && c != '\t')
    {
        return Err(format!(
            "{name} cannot contain hidden or control characters"
        ));
    }
    Ok(())
}
