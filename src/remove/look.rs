//! What a worktree holds that would go with it. Reads only.
use super::{mounts, record};
use crate::{
    create,
    project_settings::Settings,
    projects::Tree,
    sessions::{self, clean},
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    io::{self, Seek, Write},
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
    /// An earlier removal stopped half way, and Git can no longer judge the
    /// folder.
    pub leftover: bool,
    /// What is still in such a folder.
    left: Vec<String>,
    /// `git status` as Git printed it, to notice a change.
    pub status: Vec<u8>,
    pub submodules: bool,
    /// Commits on no remote, no tag and no other branch.
    commits: Vec<String>,
    commit_count: usize,
    /// The branch that has their changes in other commits, as after a squash
    /// merge.
    landed: Option<String>,
    ignored: Vec<String>,
    /// Other ignored files and folders that no build is known to make again.
    pub stray: Vec<String>,
    pub sessions: Vec<Running>,
    tasks: Vec<String>,
    /// This process runs in one of the sessions there.
    pub own: bool,
    stashes: usize,
    /// The branch was to go too when an earlier removal stopped.
    pub resumed_branch: bool,
}

/// A session, with its process because a number can come back.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub id: u64,
    pub pid: Option<u32>,
    pub name: String,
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
    let leftover = |record: record::Record| -> Result<Report, String> {
        let entry = Entry {
            root: root.to_owned(),
            head: record.head,
            branch: record.branch,
            locked: None,
        };
        // The branch may be gone already, or have moved on.
        let (commits, commit_count) = match &entry.branch {
            Some(branch) if tip(&project, branch).as_ref() == Some(&entry.head) => {
                commits(&project, &entry)?
            }
            _ => (vec![], 0),
        };
        let landed = landed(&project, &entry.head, commit_count);
        let (sessions, own) = running(root)?;
        Ok(Report {
            tree: tree(&entry.branch, &entry.head),
            branch: entry.branch,
            head: entry.head,
            missing: !exists,
            leftover: true,
            left: if exists { names(root)? } else { vec![] },
            status: vec![],
            submodules: false,
            landed,
            commits,
            commit_count,
            ignored: vec![],
            stray: vec![],
            sessions,
            tasks: vec![],
            own,
            stashes: 0,
            resumed_branch: record.delete_branch,
        })
    };
    mounts::refuse(root)?;
    let Some(entry) = list.iter().find(|e| e.root == root) else {
        let record = started
            .ok_or_else(|| format!("{} is not a worktree of this repository", root.display()))?;
        if exists && !record::same(&record, root) {
            return Err(format!(
                "{} is another folder than the one whose removal was started",
                root.display()
            ));
        }
        return leftover(record);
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
        // Git deletes in no order, so the .git file can go before the rest.
        if let Some(record) = started.filter(|r| record::same(r, root)) {
            return leftover(record);
        }
        return Err(format!("{} has lost its .git file", root.display()));
    }
    let tree = tree(&entry.branch, &entry.head);
    let (commits, commit_count) = commits(&project, entry)?;
    let (sessions, own) = running(root)?;
    let (ignored, stray) = if exists {
        ignored(root, &project, settings)?
    } else {
        (vec![], vec![])
    };
    Ok(Report {
        status: if exists { status(root)? } else { vec![] },
        submodules: exists && submodules(root)?,
        ignored,
        stray,
        tasks: tasks(state, root)?,
        stashes: stashes(&project, entry.branch.as_deref())?,
        landed: landed(&project, &entry.head, commit_count),
        commits,
        commit_count,
        sessions,
        own,
        branch: entry.branch.clone(),
        head: entry.head.clone(),
        missing: !exists,
        leftover: false,
        left: vec![],
        resumed_branch: false,
        tree,
    })
}

/// Worktrees that Git lists and whose folder is not there, with their branch
/// or the start of their commit.
pub fn absent(project: &Path) -> Vec<(PathBuf, String)> {
    let list = entries(project).unwrap_or_default().into_iter().skip(1);
    let gone = |e: &Entry| {
        let found = e.root.symlink_metadata();
        found.is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    };
    list.filter(gone)
        .map(|e| {
            let head = e.head.chars().take(7).collect();
            (e.root, e.branch.unwrap_or(head))
        })
        .collect()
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

/// The commit a branch is at.
pub fn tip(project: &Path, branch: &str) -> Option<String> {
    let name = format!("refs/heads/{branch}");
    create::run(create::git(project).args(["rev-parse", "--verify", "--quiet", &name])).ok()
}

fn names(root: &Path) -> Result<Vec<String>, String> {
    let read = || -> io::Result<Vec<String>> {
        fs::read_dir(root)?
            .map(|e| Ok(clean(&e?.file_name().to_string_lossy())))
            .collect()
    };
    let mut names = read().map_err(|e| format!("{} · {e}", root.display()))?;
    names.sort();
    Ok(names)
}

/// Every new file by its own name, so that one written later is noticed.
fn status(root: &Path) -> Result<Vec<u8>, String> {
    let index = unhidden(root)?;
    let mut git = create::git(root);
    if let Some(index) = &index {
        git.env("GIT_INDEX_FILE", index.path());
    }
    create::bytes(
        git.env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false", "status", "--porcelain=v1"])
            .args(["-z", "--untracked-files=all", "--ignore-submodules=none"]),
    )
}

/// Git says nothing about a changed file that is marked `assume-unchanged` or
/// `skip-worktree`, and deletes it. A copy of the index without the marks
/// shows it. None where no file here has one.
fn unhidden(root: &Path) -> Result<Option<tempfile::NamedTempFile>, String> {
    let list = create::bytes(create::git(root).args(["ls-files", "-v", "-z"]))?;
    let mut marked = vec![];
    for field in list.split(|&b| b == 0) {
        let [tag, b' ', path @ ..] = field else {
            continue;
        };
        let hidden = *tag == b'S' || tag.is_ascii_lowercase();
        // A sparse checkout marks the files it leaves out.
        if hidden
            && root
                .join(OsStr::from_bytes(path))
                .symlink_metadata()
                .is_ok()
        {
            marked.extend_from_slice(path);
            marked.push(0);
        }
    }
    if marked.is_empty() {
        return Ok(None);
    }
    let failed = |e: io::Error| format!("Cannot check for hidden changes · {e}");
    let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let path = create::bytes(create::git(root).args(args))?;
    let path = path.strip_suffix(b"\n").unwrap_or(&path);
    let index = tempfile::NamedTempFile::new().map_err(failed)?;
    fs::copy(OsStr::from_bytes(path), index.path()).map_err(failed)?;
    for clear in ["--no-assume-unchanged", "--no-skip-worktree"] {
        let mut paths = tempfile::tempfile().map_err(failed)?;
        paths.write_all(&marked).map_err(failed)?;
        paths.rewind().map_err(failed)?;
        create::bytes(
            create::git(root)
                .env("GIT_INDEX_FILE", index.path())
                .stdin(paths)
                .args(["update-index", "-z", clear, "--stdin"]),
        )?;
    }
    Ok(Some(index))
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

/// The main branch that has the changes of a worktree's own commits in others.
pub fn squashed(root: &Path, project: &Path) -> Option<String> {
    let head = create::run(create::git(root).args(["rev-parse", "--verify", "HEAD"])).ok()?;
    landed(project, &head, 1)
}

/// A main branch that would not change if `head` were merged into it. The
/// service leaves nothing else behind when it squashes or rebases commits. A
/// change that was reverted there would come back, so it does not count.
fn landed(project: &Path, head: &str, count: usize) -> Option<String> {
    if count == 0 {
        return None;
    }
    let read = |args: &[&str]| create::run(create::git(project).args(args)).ok();
    let mut names = read(&[
        "for-each-ref",
        "--format=%(symref:short)",
        "refs/remotes/*/HEAD",
    ])?;
    if let Some(own) = read(&["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        names += "\n";
        names += &own;
    }
    // The merge writes objects, and a look leaves none behind.
    let objects = read(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ])?;
    let spare = tempfile::tempdir().ok()?;
    names.lines().filter(|n| !n.is_empty()).find_map(|name| {
        // Commits without a change are not anywhere else.
        let common = read(&["merge-base", name, head])?;
        read(&["diff", "--quiet", &common, head])
            .is_none()
            .then_some(())?;
        let tree = read(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{tree}}"),
        ])?;
        let mut git = create::git(project);
        git.env("GIT_OBJECT_DIRECTORY", spare.path())
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &objects)
            .args(["merge-tree", "--write-tree", "--no-messages", name, head]);
        (create::run(&mut git).ok()? == tree).then(|| clean(name))
    })
}

/// A worktree keeps the repositories of its submodules to itself, in its Git
/// folder or, for one that was cloned in place, where the submodule is.
fn submodules(root: &Path) -> Result<bool, String> {
    let dir = create::bytes(create::git(root).args(["rev-parse", "--absolute-git-dir"]))?;
    let dir = Path::new(OsStr::from_bytes(dir.trim_ascii_end())).join("modules");
    if dir.is_dir() {
        return Ok(true);
    }
    let list = create::bytes(create::git(root).args(["ls-files", "-s", "-z"]))?;
    Ok(list
        .split(|&b| b == 0)
        .filter(|field| field.starts_with(b"160000 "))
        .filter_map(|field| field.splitn(2, |&b| b == b'\t').nth(1))
        .any(|path| root.join(OsStr::from_bytes(path)).join(".git").exists()))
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

/// Whether a repository has something no remote has. One that cannot be read
/// counts.
fn unsaved(repository: &Path) -> bool {
    let status = status(repository).map_or(true, |s| !s.is_empty());
    let args = "rev-list -n 1 --all HEAD --not --remotes --tags";
    status
        || create::run(create::git(repository).args(args.split(' ')))
            .map_or(true, |commit| !commit.is_empty())
}

/// Look a little way into an ignored folder for personal files and
/// repositories. Deeper down and in packages there is only what tools made.
fn search(root: &Path, dir: &[u8], depth: usize, left: &mut usize, names: &mut Vec<Vec<u8>>) {
    let path = root.join(OsStr::from_bytes(dir));
    if path.join(".git").exists() {
        if unsaved(&path) {
            names.push(dir.to_vec());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let name = entry.file_name();
        let mut path = [dir, name.as_bytes()].concat();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if depth > 0 && name != "node_modules" {
                    path.push(b'/');
                    search(root, &path, depth - 1, left, names);
                }
            }
            Ok(_) if personal(name.as_bytes()) => names.push(path),
            _ => {}
        }
    }
}

/// Ignored files worth a word: personal ones and those the project copies,
/// unless the main checkout has the same contents, and repositories with work
/// of their own. Beside them the other ignored files and folders, without the
/// output of known builds.
fn ignored(
    root: &Path,
    project: &Path,
    settings: &Settings,
) -> Result<(Vec<String>, Vec<String>), String> {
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
    let mut left = 20_000;
    let all = list(None)?;
    for name in all.split(|&b| b == 0) {
        let file = name.rsplit(|&b| b == b'/').next().unwrap_or_default();
        if name.ends_with(b"/") {
            if name != b"node_modules/" && !name.ends_with(b"/node_modules/") {
                search(root, name, 2, &mut left, &mut names);
            }
        } else if personal(file) {
            names.push(name.to_vec());
        }
    }
    if !settings.copy().is_empty() {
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
    for name in &names {
        let path = Path::new(OsStr::from_bytes(name));
        if name.ends_with(b"/") || !same(&root.join(path), &project.join(path)) {
            rows.push(clean(&path.to_string_lossy()));
        }
    }
    let names: HashSet<&[u8]> = names.iter().map(Vec::as_slice).collect();
    // Comparing many files would take longer than the names are worth.
    let mut compare = 200;
    let stray = all.split(|&b| b == 0).filter(|name| {
        let path = Path::new(OsStr::from_bytes(name));
        let file = !name.ends_with(b"/");
        let copy = file && compare > 0 && {
            compare -= 1;
            same(&root.join(path), &project.join(path))
        };
        let personal = names.contains(name);
        let made = !file && crate::resources::disk::built(&root.join(path));
        !name.is_empty() && !name.ends_with(b".DS_Store") && !copy && !personal && !made
    });
    let stray = stray.map(|name| clean(&String::from_utf8_lossy(name)));
    let stray = stray.collect();
    Ok((rows, stray))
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
fn running(root: &Path) -> Result<(Vec<Running>, bool), String> {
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
            found.push(Running {
                id: s.id.0,
                pid: s.pid,
                name: clean(&format!("#{}  {}  {program}", s.id, s.name)),
            });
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
    let open = tasks
        .iter()
        .filter(|t| !matches!(t.state(), "closed" | "cancelled"));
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
    /// Whether the changes of the commits that only this branch has are in the
    /// main branch.
    pub fn has_landed(&self) -> bool {
        self.landed.is_some()
    }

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
            add(Kind::Leftover, title, &self.left);
        }
        let changes = changes(&self.status);
        if !changes.is_empty() {
            let title = count(changes.len(), "uncommitted change", "uncommitted changes");
            add(Kind::Changes, title, &changes);
        }
        if self.commit_count > 0 && (delete_branch || self.branch.is_none()) {
            let title = count(self.commit_count, "commit", "commits");
            let title = match &self.landed {
                Some(base) => format!("{title} on no other branch, but {base} has their changes"),
                None => format!("{title} on no remote and no other branch"),
            };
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
            let names: Vec<_> = self.sessions.iter().map(|s| s.name.clone()).collect();
            let title = count(names.len(), "running session ends", "running sessions end");
            add(Kind::Sessions, title, &names);
        }
        if !self.tasks.is_empty() {
            let title = count(self.tasks.len(), "open task", "open tasks");
            add(Kind::Tasks, title, &self.tasks);
        }
        losses
    }

    /// The names of ignored files that go without a question of their own.
    pub fn strays(&self) -> Option<String> {
        const MOST: usize = 4;
        let names = self.stray.iter().take(MOST).map(String::as_str);
        let names = names.collect::<Vec<_>>().join(", ");
        match self.stray.len() {
            0 => None,
            n if n > MOST => Some(format!("{names} and {} more", n - MOST)),
            _ => Some(names),
        }
    }

    pub fn stashes(&self) -> usize {
        self.stashes
    }

    /// What stays, where someone might expect it to go, and what goes that is
    /// rarely missed.
    pub fn notes(&self, delete_branch: bool) -> Vec<String> {
        let mut notes = vec![];
        if let Some(branch) = &self.branch
            && !delete_branch
        {
            notes.push(if self.commit_count > 0 {
                let commits = count(self.commit_count, "commit", "commits");
                match &self.landed {
                    Some(base) => {
                        format!("Branch {branch} stays. {base} has the changes of its {commits}")
                    }
                    None => {
                        format!("Branch {branch} stays, with {commits} that nothing else has")
                    }
                }
            } else {
                format!("Branch {branch} stays")
            });
        }
        if let Some(stray) = self.strays() {
            notes.push(format!("Ignored files go too: {stray}"));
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
        // The archive command may clean up. Only what is new counts.
        let new_changes = more(&changes(&self.status), &changes(&earlier.status));
        let what = if self.leftover != earlier.leftover || self.missing != earlier.missing {
            "The folder"
        } else if self.head != earlier.head || self.branch != earlier.branch {
            "Its commits"
        } else if new_changes
            || more(&self.left, &earlier.left)
            || self.submodules && !earlier.submodules
        {
            "Its files"
        } else if more(&self.ignored, &earlier.ignored) {
            "Its ignored files"
        } else if self.sessions.iter().any(|s| {
            !earlier
                .sessions
                .iter()
                .any(|e| (e.id, e.pid) == (s.id, s.pid))
        }) {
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
