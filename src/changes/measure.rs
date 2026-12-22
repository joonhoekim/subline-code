//! Count the added and removed lines of the changed files. The answers stay
//! until the files, the index or the commits are others, so an idle window
//! asks Git for nothing more than the list.
use super::{Change, Kind, Report, git, load, output, patch::Hash};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    rc::Rc,
};

/// New files are read to count their lines.
const FILES: usize = 2000;
const BYTES: u64 = 16 * 1024 * 1024;
const CHECKOUTS: usize = 64;

type Lines = (u32, u32);
type Counts = HashMap<PathBuf, Option<Lines>>;

/// The counts of a section, with a number that changes when they may.
type Known = HashMap<(PathBuf, Kind), (u64, Rc<Counts>)>;

thread_local! {
    /// By checkout and section, with what it was counted from.
    static KNOWN: RefCell<Known> = RefCell::default();
}

impl Report {
    /// Slow with a large changed file. Runs on a thread of its own, so that
    /// the list and the diffs never wait for it.
    pub fn measure(&mut self, root: &Path) {
        if self.groups.is_empty() {
            return measure(root, Path::new(""), &mut self.items);
        }
        for group in &self.groups {
            let items = &mut self.items[group.range.clone()];
            measure(&root.join(&group.dir), &group.dir, items);
        }
    }

    /// Take the numbers of another report for the files that both have.
    /// Returns whether any differs.
    pub fn take_counts(&mut self, from: &Self) -> bool {
        let known: HashMap<_, _> = from.items.iter().map(|c| (&c.key, c.lines)).collect();
        let mut changed = false;
        for item in &mut self.items {
            if let Some(&lines) = known.get(&item.key) {
                changed |= item.lines != lines;
                item.lines = lines;
            }
        }
        changed
    }
}

/// The sum of the counted files.
pub fn total<'a>(items: impl IntoIterator<Item = &'a Change>) -> Lines {
    let lines = items.into_iter().filter_map(|c| c.lines);
    lines.fold((0, 0), |sum: Lines, (added, removed)| {
        (sum.0.saturating_add(added), sum.1.saturating_add(removed))
    })
}

fn stamp(print: &mut Hash, path: &Path) {
    if let Ok(m) = path.symlink_metadata() {
        for n in [
            m.dev(),
            m.ino(),
            m.size(),
            m.mtime() as u64,
            m.mtime_nsec() as u64,
            m.ctime() as u64,
            m.ctime_nsec() as u64,
        ] {
            print.add(&n.to_le_bytes());
        }
    }
    print.add(b"\n");
}

fn measure(root: &Path, dir: &Path, items: &mut [Change]) {
    if items.is_empty() {
        return;
    }
    // Before the first commit HEAD has no ID, and the answer is still good.
    let place = git(root)
        .args(["rev-parse", "--git-path", "index", "HEAD"])
        .stderr(Stdio::null())
        .output()
        .map(|out| out.stdout)
        .unwrap_or_default();
    let index = place.split(|&b| b == b'\n').next().unwrap_or_default();
    let index = root.join(OsStr::from_bytes(index));
    for part in items.chunk_by_mut(|a, b| a.key.kind == b.key.kind) {
        let kind = part[0].key.kind;
        let mut print = Hash::default();
        let mut args = vec!["diff", "--numstat", "-z", "--find-renames", "--relative"];
        args.extend(["--no-ext-diff", "--no-textconv"]);
        let range = part[0].comparison.clone();
        match (kind, &range) {
            (Kind::Changes, _) => {
                stamp(&mut print, &index);
                for item in part.iter() {
                    let path = &item.key.path;
                    print.add(path.as_os_str().as_bytes()).add(&[0]);
                    if let Ok(path) = path.strip_prefix(dir) {
                        stamp(&mut print, &root.join(path));
                    }
                }
            }
            (Kind::Staged, _) => {
                stamp(&mut print, &index);
                print.add(&place);
                args.push("--cached");
            }
            (Kind::Committed, Some(range)) => {
                print.add(range.base.as_bytes()).add(range.head.as_bytes());
                args.extend([range.base.as_str(), range.head.as_str()]);
            }
            _ => continue,
        }
        args.extend(["--", "."]);
        let print = print.finish();
        let key = (root.to_owned(), kind);
        let known = KNOWN.with_borrow(|known| known.get(&key).cloned());
        let counts = match known {
            Some((same, counts)) if same == print => counts,
            _ => {
                let Ok(bytes) = output(root, &args) else {
                    continue;
                };
                let mut counts = numbers(&bytes);
                if kind == Kind::Changes {
                    count_new(root, dir, part, &mut counts);
                }
                let counts = Rc::new(counts);
                KNOWN.with_borrow_mut(|known| {
                    if known.len() >= CHECKOUTS * 3 {
                        known.clear();
                    }
                    known.insert(key, (print, counts.clone()));
                });
                counts
            }
        };
        for item in part {
            let path = item.key.path.strip_prefix(dir).ok();
            item.lines = path.and_then(|p| counts.get(p).copied()).flatten();
        }
    }
}

/// "added TAB removed TAB path", or an empty path and then both names. A
/// binary file has dashes.
fn numbers(bytes: &[u8]) -> Counts {
    let mut fields = bytes.split(|&b| b == 0);
    let mut counts = Counts::new();
    while let Some(record) = fields.next().filter(|r| !r.is_empty()) {
        let mut parts = record.splitn(3, |&b| b == b'\t');
        let mut number = || -> Option<u32> {
            let text = std::str::from_utf8(parts.next()?).ok()?;
            text.parse().ok()
        };
        let lines = number().zip(number());
        let Some(mut path) = parts.next() else { break };
        if path.is_empty() {
            fields.next();
            let Some(to) = fields.next() else { break };
            path = to;
        }
        counts.insert(OsStr::from_bytes(path).into(), lines);
    }
    counts
}

fn count_new(root: &Path, dir: &Path, items: &[Change], counts: &mut Counts) {
    let mut room = BYTES;
    let new = items.iter().filter(|c| c.status == "??");
    for item in new.take(FILES) {
        let Ok(path) = item.key.path.strip_prefix(dir) else {
            continue;
        };
        if load::inside(root, path).is_err() {
            continue;
        }
        let path_ = root.join(path);
        if !path_.symlink_metadata().is_ok_and(|m| m.len() <= room) {
            continue;
        }
        let Ok((bytes, false)) = load::content(&path_, room) else {
            continue;
        };
        room -= bytes.len() as u64;
        if bytes[..bytes.len().min(8000)].contains(&0) {
            continue;
        }
        let breaks = bytes.iter().filter(|&&b| b == b'\n').count();
        let open = bytes.last().is_some_and(|&b| b != b'\n');
        let lines = breaks as u32 + u32::from(open);
        counts.insert(path.to_owned(), Some((lines, 0)));
    }
}

#[cfg(test)]
#[path = "measure/tests.rs"]
mod tests;
