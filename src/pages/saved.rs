//! A tab in the layout file.
use crate::{changes::load::Scope, forge::requests::Address};
use serde::{Deserialize, Serialize, de};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Saved {
    File(PathBuf),
    Diff {
        path: PathBuf,
        section: String,
    },
    Review(Scope),
    Terminal {
        id: u64,
        identity: String,
    },
    Issues {},
    Issue {
        number: u64,
    },
    Pull {},
    Requests {},
    Request(Address),
    Past {},
    Tokens {},
    /// The folder of the checkout, or empty for the worktree itself.
    Commit(PathBuf),
    History(PathBuf),
    Branch(PathBuf),
    /// A kind this version does not have, retired or newer. It is kept as it
    /// was for worktrees that are not listed now.
    #[serde(untagged)]
    Unknown(Value),
}

/// The kinds that must be well formed. A damaged one rejects the layout, so
/// that the file is not overwritten with less than it had.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
enum Known {
    File(PathBuf),
    Diff { path: PathBuf, section: String },
    Review(Scope),
    Terminal { id: u64, identity: String },
    Issues {},
    Issue { number: u64 },
    Pull {},
    Requests {},
    Request(Address),
    Past {},
    Tokens {},
    Commit(PathBuf),
    Branch(PathBuf),
    History(PathBuf),
}

const KNOWN: [&str; 14] = [
    "File", "Diff", "Review", "Terminal", "Issues", "Issue", "Pull", "Requests", "Request",
    "Commit", "Branch", "History", "Past", "Tokens",
];

impl<'de> Deserialize<'de> for Saved {
    fn deserialize<D: de::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(from)?;
        let kind = match &value {
            Value::Object(map) if map.len() == 1 => map.keys().next(),
            _ => None,
        };
        let kind = kind.ok_or_else(|| de::Error::custom("expected one kind of tab"))?;
        if !KNOWN.contains(&kind.as_str()) {
            return Ok(Self::Unknown(value));
        }
        Ok(
            match Known::deserialize(value).map_err(de::Error::custom)? {
                Known::File(path) => Self::File(path),
                Known::Diff { path, section } => Self::Diff { path, section },
                Known::Review(scope) => Self::Review(scope),
                Known::Terminal { id, identity } => Self::Terminal { id, identity },
                Known::Issues {} => Self::Issues {},
                Known::Issue { number } => Self::Issue { number },
                Known::Pull {} => Self::Pull {},
                Known::Requests {} => Self::Requests {},
                Known::Request(address) => Self::Request(address),
                Known::Past {} => Self::Past {},
                Known::Tokens {} => Self::Tokens {},
                Known::Commit(dir) => Self::Commit(dir),
                Known::History(dir) => Self::History(dir),
                Known::Branch(dir) => Self::Branch(dir),
            },
        )
    }
}

/// Whether a saved path stays below the worktree.
pub fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_kind_is_kept_as_it_was_and_a_damaged_one_is_an_error() {
        for text in [
            r#"{"File":"src/a.rs"}"#,
            r#"{"Commit":""}"#,
            r#"{"History":"sub"}"#,
            r#"{"Branch":"a"}"#,
            r#"{"Diff":{"path":"a","section":"Staged"}}"#,
            r#"{"Review":{"dir":"","set":"Branch"}}"#,
            r#"{"Review":{"dir":"a","set":{"Commit":"0123abcd"}}}"#,
            r#"{"Terminal":{"id":7,"identity":"birth"}}"#,
            r#"{"Issues":{}}"#,
            r#"{"Issue":{"number":12}}"#,
            r#"{"Pull":{}}"#,
            r#"{"Requests":{}}"#,
            r#"{"Request":{"repo":{"kind":"github","host":"github.com","path":"o/r"},"number":7}}"#,
            r#"{"Past":{}}"#,
            r#"{"Tokens":{}}"#,
        ] {
            let saved: Saved = serde_json::from_str(text).unwrap();
            assert!(!matches!(saved, Saved::Unknown(_)), "{text}");
            assert_eq!(serde_json::to_string(&saved).unwrap(), text);
        }
        for text in [r#"{"Task":42}"#, r#"{"Board":{"id":1,"rows":[2]}}"#] {
            let saved: Saved = serde_json::from_str(text).unwrap();
            assert!(matches!(saved, Saved::Unknown(_)), "{text}");
            assert_eq!(serde_json::to_string(&saved).unwrap(), text);
        }
        for text in [
            r#"{"File":3}"#,
            r#"{"Review":{"dir":"","set":"Other"}}"#,
            r#"{"Terminal":{"id":7}}"#,
            r#"{"Issue":{}}"#,
            r#"{"Diff":{"path":"a","section":"Staged","more":1}}"#,
            r#"{"Task":1,"File":"a"}"#,
            r#""File""#,
        ] {
            assert!(serde_json::from_str::<Saved>(text).is_err(), "{text}");
        }
    }
}
