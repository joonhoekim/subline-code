//! Where the agents of this machine keep their conversations.
use super::hash;
use crate::transcript::{Kind, opencode};
use rusqlite::Connection;
use std::{
    collections::HashMap,
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// More records than anyone has. A folder that holds more is not read on.
const MOST: usize = 200_000;

/// One conversation. Times are milliseconds since 1970.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    pub kind: Kind,
    /// Another one means that the contents have to be read from the start.
    pub stamp: u64,
    pub size: u64,
    pub updated: u64,
    /// Another agent started it. Its tokens count and its words are left out.
    pub helper: bool,
    pub folder: Option<String>,
    pub id: Option<String>,
    /// Messages from before were copied from another conversation.
    pub began: u64,
}

/// The folders to look in.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    pub claude: Vec<PathBuf>,
    pub codex: Option<PathBuf>,
    pub gemini: Option<PathBuf>,
    pub opencode: Option<PathBuf>,
}

impl Roots {
    pub fn here() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|h| h.is_absolute());
        let at = |name: &str, below: &str| {
            let own = env::var_os(name)
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute());
            own.or_else(|| Some(home.as_ref()?.join(below)))
        };
        Self {
            claude: at("CLAUDE_CONFIG_DIR", ".claude").into_iter().collect(),
            codex: at("CODEX_HOME", ".codex"),
            gemini: at("GEMINI_CLI_HOME", "").map(|dir| dir.join(".gemini")),
            opencode: opencode::database(),
        }
    }

    /// Every conversation, the newest first, and the places that could not be
    /// read now. Nobody knows what those have.
    pub fn list(&self) -> (Vec<Source>, Vec<PathBuf>) {
        let (mut all, mut unknown) = (vec![], vec![]);
        for root in &self.claude {
            walk(&root.join("projects"), 5, &mut all, &mut unknown, &|path| {
                let stem = path.file_stem()?.to_str()?;
                let helper = stem.starts_with("agent-")
                    || path.components().any(|c| c.as_os_str() == "subagents");
                (path.extension()? == "jsonl").then_some((Kind::Claude, helper))
            });
        }
        if let Some(root) = &self.codex {
            for folder in ["sessions", "archived_sessions"] {
                walk(&root.join(folder), 5, &mut all, &mut unknown, &|path| {
                    let name = path.file_name()?.to_str()?;
                    let ours = name.starts_with("rollout-") && name.ends_with(".jsonl");
                    ours.then_some((Kind::Codex, false))
                });
            }
        }
        if let Some(root) = &self.gemini {
            walk(&root.join("tmp"), 5, &mut all, &mut unknown, &|path| {
                let folder = path.parent()?;
                let helper = folder.file_name()? != "chats";
                let chats = !helper || folder.parent()?.file_name()? == "chats";
                let known = ["json", "jsonl"]
                    .iter()
                    .any(|e| path.extension().is_some_and(|x| x == *e));
                (chats && known).then_some((Kind::Gemini, helper))
            });
        }
        if let Some(path) = &self.opencode {
            match database(path) {
                Ok(found) => all.extend(found),
                // Nobody who has no OpenCode needs to hear about its database.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => unknown.push(path.clone()),
            }
        }
        all.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.path.cmp(&b.path)));
        (all, unknown)
    }
}

fn walk(
    dir: &Path,
    depth: usize,
    all: &mut Vec<Source>,
    unknown: &mut Vec<PathBuf>,
    take: &dyn Fn(&Path) -> Option<(Kind, bool)>,
) {
    let entries = fs::read_dir(dir);
    if entries
        .as_ref()
        .is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
    {
        unknown.push(dir.to_owned());
    }
    for entry in entries.into_iter().flatten().flatten() {
        if all.len() >= MOST {
            return;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth > 1 {
            walk(&path, depth - 1, all, unknown, take);
        } else if kind.is_file()
            && let Some((kind, helper)) = take(&path)
            && let Ok(meta) = entry.metadata()
        {
            let changed = meta.modified().ok();
            let updated = changed.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            let updated = updated.unwrap_or_default();
            let stamp = if kind == Kind::Gemini {
                hash(&(meta.ino(), meta.len(), updated))
            } else {
                hash(&(meta.dev(), meta.ino()))
            };
            all.push(Source {
                path,
                kind,
                stamp,
                size: meta.len(),
                updated: updated.as_millis() as u64,
                helper,
                folder: None,
                id: None,
                began: 0,
            });
        }
    }
}

fn database(path: &Path) -> io::Result<Vec<Source>> {
    let db = opencode::open(path)?;
    // One that is damaged or locked has no tables either, as far as `has` tells.
    let read = db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()));
    read.map_err(io::Error::other)?;
    let mut all = HashMap::new();
    for (sessions, messages) in [("session", "message"), ("session_v2", "session_message")] {
        if opencode::has(&db, sessions) && opencode::has(&db, messages) {
            rows(&db, path, sessions, messages, &mut all).map_err(io::Error::other)?;
        }
    }
    Ok(all.into_values().collect())
}

fn rows(
    db: &Connection,
    path: &Path,
    sessions: &str,
    messages: &str,
    all: &mut HashMap<String, Source>,
) -> rusqlite::Result<()> {
    let query = format!(
        "SELECT s.id, s.parent_id IS NOT NULL, s.directory, s.time_created, s.time_updated,
            m.many, m.latest
        FROM {sessions} s JOIN (SELECT session_id, count(*) many, max(time_updated) latest
            FROM {messages} GROUP BY session_id) m ON m.session_id = s.id
        LIMIT {MOST}"
    );
    let mut rows = db.prepare(&query)?;
    let mut rows = rows.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let (own, many, latest): (i64, i64, i64) = (row.get(4)?, row.get(5)?, row.get(6)?);
        let source = Source {
            path: path.join(&id),
            kind: Kind::OpenCode,
            stamp: hash(&(sessions, own, many, latest)),
            size: many.max(0) as u64,
            updated: own.max(latest).max(0) as u64,
            helper: row.get(1)?,
            folder: Some(row.get(2)?),
            began: row.get::<_, i64>(3)?.max(0) as u64,
            id: Some(id.clone()),
        };
        // The newer tables follow and win.
        all.insert(id, source);
    }
    Ok(())
}
