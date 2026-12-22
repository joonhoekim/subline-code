//! What the folders of the tree hold, and which of it Git ignores. A refresh
//! runs on a thread. The input thread lists folders too, for a click that opens
//! one, but it never runs Git: it uses the answer of the last refresh.
use super::{Stamp, check_path, clean};
use crate::changes::repo;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs, io,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    thread,
};

/// What the tree shows beside ordinary files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub hidden: bool,
    pub ignored: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            hidden: true,
            ignored: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub label: String,
    pub levels: Vec<bool>,
    pub directory: bool,
    pub expanded: bool,
    pub ignored: bool,
}

/// The ignored paths, or None before Git was asked.
pub(super) type Ignored = Option<Arc<HashSet<PathBuf>>>;

pub(crate) struct TreeWatch {
    pub(super) root: PathBuf,
    pub(super) expanded: HashSet<PathBuf>,
    pub(super) filter: Filter,
    /// None reads the tree in any case.
    pub(super) stamps: Option<Stamps>,
    pub(super) ignored: Ignored,
}

/// The state of each folder and of the ignore rules in it.
pub(super) type Stamps = HashMap<PathBuf, [Option<Stamp>; 2]>;

pub(crate) struct Listing {
    pub(super) entries: Vec<Entry>,
    pub(super) expanded: HashSet<PathBuf>,
    pub(super) error: Option<String>,
    pub(super) stamps: Option<Stamps>,
    pub(super) ignored: Ignored,
}

struct Item {
    path: PathBuf,
    label: String,
    directory: bool,
}

#[derive(Default)]
struct Folder {
    items: Vec<Item>,
    /// Git answers for this folder and what is below it.
    checkout: bool,
}

fn read(path: &Path) -> io::Result<Folder> {
    check_path(path)?;
    let mut folder = Folder::default();
    for item in fs::read_dir(path)? {
        let item = item?;
        let kind = item.file_type()?;
        let name = item.file_name();
        if name == ".git" {
            folder.checkout = true;
            continue;
        }
        if !kind.is_dir() && !kind.is_file() || kind.is_dir() && (name == ".hg" || name == ".svn") {
            continue;
        }
        folder.items.push(Item {
            path: item.path(),
            label: clean(&name.to_string_lossy()).replace(crate::sessions::reorders, "�"),
            directory: kind.is_dir(),
        });
    }
    folder.items.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(folder)
}

/// Folders that tools fill, for a place where Git has no answer.
fn generated(item: &Item) -> bool {
    item.directory
        && matches!(
            &*item.label,
            "target"
                | "node_modules"
                | "dist"
                | "build"
                | ".next"
                | ".cache"
                | "__pycache__"
                | ".venv"
        )
}

/// Ask Git about paths of one checkout. None when it cannot tell.
fn ask(checkout: &Path, paths: &[&Path]) -> Option<HashSet<PathBuf>> {
    let mut command = repo::command(checkout);
    command
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(["check-ignore", "-z", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let mut input = child.stdin.take()?;
    let mut names = vec![];
    for path in paths {
        names.extend(path.strip_prefix(checkout).ok()?.as_os_str().as_bytes());
        names.push(0);
    }
    let out = thread::scope(|scope| {
        // Git answers while it reads, and either side can fill its pipe.
        scope.spawn(move || input.write_all(&names));
        child.wait_with_output()
    });
    let out = out.ok()?;
    // 1 says that none is ignored.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return None;
    }
    let found = out.stdout.split(|&b| b == 0).filter(|p| !p.is_empty());
    Some(found.map(|p| checkout.join(OsStr::from_bytes(p))).collect())
}

/// The ignored ones of everything that was read.
fn ignored(root: &Path, folders: &HashMap<PathBuf, Folder>) -> HashSet<PathBuf> {
    let mut parts: HashMap<&Path, Vec<&Item>> = HashMap::new();
    for (path, folder) in folders {
        let owns = |at: &&Path| folders.get(*at).is_some_and(|f| f.checkout);
        let inside = path.ancestors().take_while(|at| at.starts_with(root));
        let checkout = inside.into_iter().find(owns).unwrap_or(root);
        parts.entry(checkout).or_default().extend(&folder.items);
    }
    let mut all = HashSet::new();
    for (checkout, items) in parts {
        if items.is_empty() {
            continue;
        }
        let paths: Vec<_> = items.iter().map(|item| item.path.as_path()).collect();
        let own = folders.get(checkout).is_some_and(|f| f.checkout);
        // A folder that some repository around it ignores as a whole was
        // opened on purpose.
        let answer = ask(checkout, &paths).filter(|found| own || found.len() < paths.len());
        match answer {
            Some(found) => all.extend(found),
            None => {
                let names = items.iter().filter(|item| generated(item));
                all.extend(names.map(|item| item.path.clone()));
            }
        }
    }
    all
}

impl TreeWatch {
    fn look(&self) -> Stamps {
        let stamp = |path: &Path| path.symlink_metadata().map(Stamp::of).ok();
        std::iter::once(&self.root)
            .chain(&self.expanded)
            .map(|path| {
                let folder = check_path(path).ok().and_then(|()| stamp(path));
                (path.clone(), [folder, stamp(&path.join(".gitignore"))])
            })
            .collect()
    }

    /// Read the tree if it changed.
    pub(crate) fn scan(self) -> Option<Listing> {
        let stamps = self.look();
        if self.stamps.as_ref() == Some(&stamps) {
            return None;
        }
        Some(self.list(Some(stamps)))
    }

    /// Read the tree now, with what is known about ignored files.
    pub(super) fn peek(self) -> Listing {
        self.list(None)
    }

    /// Without stamps this is a first look, which a refresh completes.
    fn list(self, stamps: Option<Stamps>) -> Listing {
        let mut listing = Listing {
            entries: vec![],
            expanded: HashSet::new(),
            error: None,
            stamps,
            ignored: self.ignored,
        };
        let mut folders = HashMap::new();
        let mut open = vec![self.root.clone()];
        while let Some(path) = open.pop() {
            match read(&path) {
                Ok(folder) => {
                    let below = folder.items.iter().filter(|item| item.directory);
                    open.extend(
                        below
                            .filter(|item| self.expanded.contains(&item.path))
                            .map(|item| item.path.clone()),
                    );
                    folders.insert(path, folder);
                }
                Err(e) if path == self.root => {
                    listing.error = Some(format!("Cannot read folder · {e}"));
                }
                // It is folded, and can be opened again.
                Err(_) => {}
            }
        }
        if listing.stamps.is_some() {
            listing.ignored = Some(Arc::new(ignored(&self.root, &folders)));
        }
        let rows = Rows {
            folders: &folders,
            ignored: listing.ignored.as_deref(),
            filter: self.filter,
        };
        rows.add(&self.root, None, &mut listing.entries);
        let open = listing.entries.iter().filter(|e| e.expanded);
        listing.expanded = open.map(|e| e.path.clone()).collect();
        listing
    }
}

struct Rows<'a> {
    folders: &'a HashMap<PathBuf, Folder>,
    ignored: Option<&'a HashSet<PathBuf>>,
    filter: Filter,
}

impl Rows<'_> {
    fn add(&self, folder: &Path, levels: Option<&[bool]>, entries: &mut Vec<Entry>) {
        let Some(folder) = self.folders.get(folder) else {
            return;
        };
        let ignored = |item: &Item| match self.ignored {
            Some(known) => known.contains(&item.path),
            None => generated(item),
        };
        let items = folder.items.iter().map(|item| (item, ignored(item)));
        let shown = items.filter(|(item, ignored)| {
            (self.filter.hidden || !item.label.starts_with('.'))
                && (self.filter.ignored || !ignored)
        });
        let mut shown = shown.peekable();
        while let Some((item, ignored)) = shown.next() {
            // The first level has no lines.
            let mut own = levels.unwrap_or_default().to_vec();
            if levels.is_some() {
                own.push(shown.peek().is_some());
            }
            let expanded = self.folders.contains_key(&item.path);
            entries.push(Entry {
                path: item.path.clone(),
                label: item.label.clone(),
                levels: own.clone(),
                directory: item.directory,
                expanded,
                ignored,
            });
            if expanded {
                self.add(&item.path, Some(&own), entries);
            }
        }
    }
}
