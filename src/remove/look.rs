//! What a worktree holds that would go with it. Reads only.
use super::record;
use crate::{
    create,
    project_settings::Settings,
    projects::Tree,
    sessions::{self, clean},
};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use subline_core::Store;
use subline_terminal_proto as wire;

/// Something that would be lost. Each has a flag for a command that nobody
/// can answer a question for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Changes,
    Commits,
    Submodules,
    Ignored,
    Sessions,
    Tasks,
    Leftover,
}

impl Kind {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Changes => "--discard-changes",
            Self::Commits => "--discard-commits",
            Self::Submodules => "--discard-submodules",
            Self::Ignored => "--discard-ignored",
            Self::Sessions => "--end-sessions",
            Self::Tasks => "--abandon-tasks",
            Self::Leftover => "--delete-leftover",
        }
    }
}

pub struct Loss {
    pub kind: Kind,
    pub title: String,
    pub items: Vec<String>,
}

/// An entry of `git worktree list`.
#[derive(Debug, Default)]
pub struct Entry {
    pub root: PathBuf,
    head: String,
    branch: Option<String>,
    locked: Option<String>,
}

pub fn entries(project: &Path) -> Result<Vec<Entry>, String> {
    let listing =
        create::bytes(create::git(project).args(["worktree", "list", "--porcelain", "-z"]))?;
    let mut entries: Vec<Entry> = vec![];
    for field in listing.split(|&b| b == 0) {
        let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
        if let Some(path) = field.strip_prefix(b"worktree ") {
            entries.push(Entry {
                root: OsStr::from_bytes(path).into(),
                ..Entry::default()
            });
        } else if let Some(entry) = entries.last_mut() {
            if let Some(head) = field.strip_prefix(b"HEAD ") {
                entry.head = text(head);
            } else if let Some(name) = field.strip_prefix(b"branch refs/heads/") {
                entry.branch = Some(text(name));
            } else if let Some(reason) = field.strip_prefix(b"locked") {
                entry.locked = Some(clean(text(reason).trim()));
            }
        }
    }
    Ok(entries)
}

#[derive(Clone, Debug)]
pub struct Report {
    pub tree: Tree,
    /// None on a detached HEAD.
    pub branch: Option<String>,
    pub head: String,
    /// Git lists it, but the folder is gone.
    pub missing: bool,
    /// Git dropped it in an earlier removal, but the folder is still there.
    pub leftover: bool,
    /// `git status` as Git printed it, to notice a change.
    pub status: Vec<u8>,
    pub submodules: bool,
    /// Commits on no remote, no tag and no other branch.
    commits: Vec<String>,
    commit_count: usize,
    ignored: Vec<String>,
    pub sessions: Vec<(u64, String)>,
    tasks: Vec<String>,
    /// This process runs in one of the sessions there.
    pub own: bool,
    stashes: usize,
    /// The branch was to go too when an earlier removal stopped.
    pub resumed_branch: bool,
}

/// `hint` is a checkout of the repository, for a folder that is gone.
pub fn look(
    root: &Path,
    hint: Option<&Path>,
    settings: &Settings,
    state: &Path,
) -> Result<Report, String> {
    direct(root)?;
    let started = record::find(state, root)?;
    let exists = root.symlink_metadata().is_ok();
    let linked = root.join(".git").is_file();
    if exists && root.join(".git").is_dir() {
        return Err(format!(
            "{} is a repository's main checkout",
            root.display()
        ));
    }
    let from = if linked && entries(root).is_ok() {
        root.to_owned()
    } else if let Some(record) = &started {
        record.project()
    } else {
        hint.unwrap_or(root).to_owned()
    };
    let list = entries(&from).map_err(|_| format!("{} is not a Git worktree", root.display()))?;
    let project = list.first().map(|e| e.root.clone()).unwrap_or_default();
    if project == root {
        return Err("The main checkout cannot be removed".into());
    }
    let tree = |branch: &Option<String>, head: &str| Tree {
        folder: None,
        project: project.clone(),
        root: root.to_owned(),
        git: true,
        branch: branch
            .clone()
            .unwrap_or_else(|| head.chars().take(7).collect()),
    };
    let Some(entry) = list.iter().find(|e| e.root == root) else {
        let record = started
            .ok_or_else(|| format!("{} is not a worktree of this repository", root.display()))?;
        if exists && !record::same(&record, root) {
            return Err(format!(
                "{} is another folder than the one whose removal was started",
                root.display()
            ));
        }
        return Ok(Report {
            tree: tree(&record.branch, &record.head),
            branch: record.branch,
            head: record.head,
            missing: !exists,
            leftover: true,
            status: vec![],
            submodules: false,
            commits: vec![],
            commit_count: 0,
            ignored: vec![],
            sessions: vec![],
            tasks: vec![],
            own: false,
            stashes: 0,
            resumed_branch: record.delete_branch,
        });
    };
    if let Some(reason) = &entry.locked {
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!(" ({reason})")
        };
        return Err(format!(
            "The worktree is locked{reason}. Unlock it with git worktree unlock"
        ));
    }
    let nested = list
        .iter()
        .find(|e| e.root != root && e.root.starts_with(root));
    if let Some(nested) = nested {
        return Err(format!(
            "It contains the worktree {}. Remove that one first",
            nested.root.display()
        ));
    }
    if exists && !linked {
        return Err(format!("{} has lost its .git file", root.display()));
    }
    let tree = tree(&entry.branch, &entry.head);
    let (commits, commit_count) = commits(&project, entry)?;
    let (sessions, own) = running(root)?;
    Ok(Report {
        status: if exists { status(root)? } else { vec![] },
        submodules: exists && submodules(root)?,
        ignored: if exists {
            ignored(root, &project, settings)?
        } else {
            vec![]
        },
        tasks: tasks(state, root)?,
        stashes: stashes(&project, entry.branch.as_deref())?,
        commits,
        commit_count,
        sessions,
        own,
        branch: entry.branch.clone(),
        head: entry.head.clone(),
        missing: !exists,
        leftover: false,
        resumed_branch: false,
        tree,
    })
}

/// Refuse a path that reaches its folder through a link.
fn direct(root: &Path) -> Result<(), String> {
    let real = match root.canonicalize() {
        Ok(real) => real,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = root.parent().and_then(|p| p.canonicalize().ok());
            match (parent, root.file_name()) {
                (Some(parent), Some(name)) if !root.is_symlink() => parent.join(name),
                (None, Some(_)) if !root.is_symlink() => return Ok(()),
                _ => return Err(format!("{} is a broken link", root.display())),
            }
        }
        Err(e) => return Err(format!("{} · {e}", root.display())),
    };
    if real != root {
        return Err(format!(
            "{} leads through a link. Name the folder itself: {}",
            root.display(),
            real.display()
        ));
    }
    Ok(())
}

fn status(root: &Path) -> Result<Vec<u8>, String> {
    create::bytes(
        create::git(root)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false", "status", "--porcelain=v1"])
            .args(["-z", "--untracked-files=normal", "--ignore-submodules=none"]),
    )
}

/// The changed paths, one for a renamed file.
fn changes(status: &[u8]) -> Vec<String> {
    let mut fields = status.split(|&b| b == 0).filter(|f| f.len() > 3);
    let mut rows = vec![];
    while let Some(field) = fields.next() {
        let text = String::from_utf8_lossy(field);
        rows.push(match text.strip_prefix("?? ") {
            Some(path) => format!("new  {}", clean(path)),
            None => clean(&text),
        });
        if matches!(field[0], b'R' | b'C') || matches!(field[1], b'R' | b'C') {
            fields.next();
        }
    }
    rows
}

fn commits(project: &Path, entry: &Entry) -> Result<(Vec<String>, usize), String> {
    if entry.head.is_empty() || entry.head.bytes().all(|b| b == b'0') {
        return Ok((vec![], 0));
    }
    let mut args = vec![
        entry.head.clone(),
        "--not".into(),
        "--remotes".into(),
        "--tags".into(),
    ];
    if let Some(branch) = &entry.branch {
        args.push(format!("--exclude={branch}"));
    }
    args.push("--branches".into());
    let count = create::run(
        create::git(project)
            .args(["rev-list", "--count"])
            .args(&args),
    )?;
    let count = count.parse().map_err(|_| "Could not count the commits")?;
    if count == 0 {
        return Ok((vec![], 0));
    }
    let log = create::run(
        create::git(project)
            .args(["log", "--format=%h %s", "--no-show-signature", "-n", "10"])
            .args(&args),
    )?;
    let mut rows: Vec<_> = log.lines().map(clean).collect();
    if count > rows.len() {
        rows.push(format!("and {} more", count - rows.len()));
    }
    Ok((rows, count))
}

/// A worktree keeps the repositories of its submodules to itself.
fn submodules(root: &Path) -> Result<bool, String> {
    let dir = create::bytes(create::git(root).args(["rev-parse", "--absolute-git-dir"]))?;
    let dir = Path::new(OsStr::from_bytes(dir.trim_ascii_end())).join("modules");
    Ok(fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some()))
}

fn stashes(project: &Path, branch: Option<&str>) -> Result<usize, String> {
    let Some(branch) = branch else { return Ok(0) };
    let list = create::run(create::git(project).args(["stash", "list", "--format=%gs"]))?;
    let on = [format!("WIP on {branch}: "), format!("On {branch}: ")];
    Ok(list
        .lines()
        .filter(|l| on.iter().any(|on| l.starts_with(on)))
        .count())
}

/// Files a person fills in by hand, as opposed to what a build makes.
fn personal(name: &[u8]) -> bool {
    name.starts_with(b".env")
        || [&b".local"[..], b".pem", b".key", b".secret"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// Ignored files worth a word: personal ones and those the project copies,
/// unless the main checkout has the same contents. Build folders are not
/// opened, only checked for being a repository.
fn ignored(root: &Path, project: &Path, settings: &Settings) -> Result<Vec<String>, String> {
    let list = |extra: Option<&Path>| {
        let mut git = create::git(root);
        git.args(["ls-files", "-z", "--others", "--ignored", "--directory"]);
        match extra {
            None => git.arg("--exclude-standard"),
            Some(rules) => {
                let mut option = std::ffi::OsString::from("--exclude-from=");
                option.push(rules);
                git.arg(option)
            }
        };
        create::bytes(&mut git)
    };
    let mut names: Vec<Vec<u8>> = vec![];
    for name in list(None)?.split(|&b| b == 0) {
        let file = name.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let path = root.join(OsStr::from_bytes(name));
        let repository = name.ends_with(b"/") && path.join(".git").exists();
        if personal(file) || repository {
            names.push(name.to_vec());
        }
    }
    if !settings.copy().is_empty() {
        use std::io::Write;
        let failed = |e: io::Error| format!("Cannot list ignored files · {e}");
        let mut rules = tempfile::NamedTempFile::new().map_err(failed)?;
        for pattern in settings.copy() {
            writeln!(rules, "{pattern}").map_err(failed)?;
        }
        let copied = list(Some(rules.path()))?;
        let files = copied.split(|&b| b == 0);
        names.extend(
            files
                .filter(|n| !n.is_empty() && !n.ends_with(b"/"))
                .map(Into::into),
        );
    }
    names.sort();
    names.dedup();
    let mut rows = vec![];
    for name in names {
        let path = Path::new(OsStr::from_bytes(&name));
        if name.ends_with(b"/") || !same(&root.join(path), &project.join(path)) {
            rows.push(clean(&path.to_string_lossy()));
        }
    }
    Ok(rows)
}

fn same(one: &Path, other: &Path) -> bool {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let (Ok(a), Ok(b)) = (one.symlink_metadata(), other.symlink_metadata()) else {
        return false;
    };
    if a.is_symlink() && b.is_symlink() {
        return fs::read_link(one).ok() == fs::read_link(other).ok();
    }
    a.is_file()
        && b.is_file()
        && a.len() == b.len()
        && a.len() <= LIMIT
        && fs::read(one)
            .ok()
            .is_some_and(|a| fs::read(other).ok() == Some(a))
}

/// The sessions in this folder, and whether this process is in one of them.
fn running(root: &Path) -> Result<(Vec<(u64, String)>, bool), String> {
    let failed = |e: io::Error| format!("Could not check for running sessions · {e}");
    let mut socket = match crate::daemon::connect_existing() {
        Ok(socket) => sessions::hello(socket).map_err(failed)?,
        // Without a daemon there are none.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok((vec![], false));
        }
        Err(e) => return Err(failed(e)),
    };
    let list = sessions::list(&mut socket).map_err(failed)?;
    let own = wire::env::own_session();
    let inside = |s: &&wire::SessionInfo| {
        let mut dirs = [&s.dir, &s.cwd].into_iter().flatten();
        s.ended.is_none()
            && dirs.any(|d| {
                let dir = Path::new(d);
                dir.starts_with(root) || dir.canonicalize().is_ok_and(|d| d.starts_with(root))
            })
    };
    let mut own_inside = false;
    let mut found = vec![];
    for s in list.iter().filter(inside) {
        if Some(s.id) == own {
            own_inside = true;
        } else if !sessions::is_workbench(&s.name, s.program.as_deref()) {
            let program = s.program.as_deref().unwrap_or("shell");
            found.push((s.id.0, clean(&format!("#{}  {}  {program}", s.id, s.name))));
        }
    }
    Ok((found, own_inside))
}

fn tasks(state: &Path, root: &Path) -> Result<Vec<String>, String> {
    // The store keeps only UTF-8 paths.
    if root.to_str().is_none() {
        return Ok(vec![]);
    }
    let failed = |e| format!("Could not check for tasks · {e:#}");
    let Some(store) = Store::reader(state).map_err(failed)? else {
        return Ok(vec![]);
    };
    let tasks = store.list(root).map_err(failed)?;
    let open = tasks.iter().filter(|t| t.state() != "closed");
    Ok(open
        .map(|t| {
            format!(
                "T{}  {}  {}",
                t.id,
                t.state(),
                clean(&t.goal.replace('\n', " "))
            )
        })
        .collect())
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Report {
    /// What this removal would lose, the hardest to get back first.
    pub fn losses(&self, delete_branch: bool) -> Vec<Loss> {
        let mut losses = vec![];
        let mut add = |kind, title: String, items: &[String]| {
            losses.push(Loss {
                kind,
                title,
                items: items.to_vec(),
            });
        };
        if self.leftover && !self.missing {
            let title = "Files that Git left in the folder".into();
            add(Kind::Leftover, title, &[]);
        }
        let changes = changes(&self.status);
        if !changes.is_empty() {
            let title = count(changes.len(), "uncommitted change", "uncommitted changes");
            add(Kind::Changes, title, &changes);
        }
        if self.commit_count > 0 && (delete_branch || self.branch.is_none()) {
            let title = count(self.commit_count, "commit", "commits");
            let title = format!("{title} on no remote and no other branch");
            add(Kind::Commits, title, &self.commits);
        }
        if self.submodules {
            let title = "Submodules with commits, branches and stashes of their own".into();
            add(Kind::Submodules, title, &[]);
        }
        if !self.ignored.is_empty() {
            let title = "Ignored files that differ from the main checkout".into();
            add(Kind::Ignored, title, &self.ignored);
        }
        if !self.sessions.is_empty() {
            let names: Vec<_> = self.sessions.iter().map(|(_, name)| name.clone()).collect();
            let title = count(names.len(), "running session", "running sessions");
            add(Kind::Sessions, title, &names);
        }
        if !self.tasks.is_empty() {
            let title = count(self.tasks.len(), "open task", "open tasks");
            add(Kind::Tasks, title, &self.tasks);
        }
        losses
    }

    /// What stays, where someone might expect it to go.
    pub fn notes(&self, delete_branch: bool) -> Vec<String> {
        let mut notes = vec![];
        if let Some(branch) = &self.branch
            && !delete_branch
        {
            notes.push(if self.commit_count > 0 {
                let commits = count(self.commit_count, "commit", "commits");
                format!("Branch {branch} stays, with {commits} that nothing else has")
            } else {
                format!("Branch {branch} stays")
            });
        }
        if self.stashes > 0 {
            let stashes = count(self.stashes, "stash", "stashes");
            notes.push(format!(
                "{stashes} made on the branch stay in the repository"
            ));
        }
        notes
    }

    /// The report as lines, for a dialog or a terminal.
    pub fn lines(&self, delete_branch: bool) -> Vec<String> {
        const MOST: usize = 12;
        let mut lines = vec![];
        for loss in self.losses(delete_branch) {
            lines.push(loss.title);
            let hidden = loss.items.len().saturating_sub(MOST);
            lines.extend(loss.items.iter().take(MOST).map(|i| format!("  {i}")));
            if hidden > 0 {
                lines.push(format!("  and {hidden} more"));
            }
        }
        lines
    }

    pub fn json(&self, delete_branch: bool) -> serde_json::Value {
        let losses = self.losses(delete_branch).into_iter().map(|loss| {
            serde_json::json!({
                "flag": loss.kind.flag(),
                "title": loss.title,
                "items": loss.items,
            })
        });
        serde_json::json!({
            "worktree": self.tree.root.to_string_lossy(),
            "project": self.tree.project.to_string_lossy(),
            "branch": self.branch,
            "delete_branch": delete_branch,
            "losses": losses.collect::<Vec<_>>(),
            "notes": self.notes(delete_branch),
        })
    }

    /// What this newer look has that the earlier one did not show.
    pub fn beyond(&self, earlier: &Self) -> Option<String> {
        let more = |now: &[String], then: &[String]| now.iter().any(|i| !then.contains(i));
        let what = if self.head != earlier.head || self.branch != earlier.branch {
            "Its commits"
        } else if self.status != earlier.status || self.submodules && !earlier.submodules {
            "Its files"
        } else if more(&self.ignored, &earlier.ignored) {
            "Its ignored files"
        } else if self
            .sessions
            .iter()
            .any(|(id, _)| !earlier.sessions.iter().any(|(old, _)| old == id))
        {
            "Its sessions"
        } else if self.commit_count > earlier.commit_count {
            "The other branches"
        } else if self.tasks.len() > earlier.tasks.len() {
            "Its tasks"
        } else {
            return None;
        };
        Some(format!("{what} changed since you looked"))
    }
}
