//! How much worktrees take on disk, and how much of it a build can make again.
//! The walk reads names and sizes only. It follows no link and leaves the disk
//! it started on for no other.
use super::Space;
use std::{
    collections::HashSet,
    ffi::{CString, OsStr},
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub root: PathBuf,
    /// All of it, with the folders below.
    pub total: u64,
    /// Folders with the output of a build or with installed packages, the
    /// largest first.
    pub built: Vec<(PathBuf, u64)>,
    /// Folders that could not be read, which the total leaves out.
    pub unread: usize,
}

impl Tree {
    pub fn rebuildable(&self) -> u64 {
        self.built.iter().map(|(_, size)| size).sum()
    }
}

/// Folders that a tool fills again by itself. `target` and `build` can also be
/// names somebody chose, so those need a sign of the tool.
pub fn built(path: &Path) -> bool {
    let has = |dir: &Path, name: &str| dir.join(name).symlink_metadata().is_ok();
    let beside = |name| path.parent().is_some_and(|dir| has(dir, name));
    match path.file_name().and_then(OsStr::to_str) {
        Some("node_modules" | ".venv" | ".next" | ".gradle" | "__pycache__") => true,
        Some("target") => has(path, "CACHEDIR.TAG") || beside("Cargo.toml") || beside("pom.xml"),
        Some("build") => {
            has(path, "CMakeCache.txt") || beside("build.gradle") || beside("build.gradle.kts")
        }
        _ => false,
    }
}

/// Measure `root` without the folders in `others`, which are measured on their
/// own. None when it was stopped or is gone.
pub fn measure(root: &Path, others: &HashSet<PathBuf>, stop: &AtomicBool) -> Option<Tree> {
    let start = root.symlink_metadata().ok().filter(|m| m.is_dir())?;
    let mut tree = Tree {
        root: root.to_owned(),
        total: start.blocks() * 512,
        ..Tree::default()
    };
    // A file with several names takes its room once.
    let mut linked = HashSet::new();
    // Each folder with the place of its build folder in `built`.
    let mut pending = vec![(root.to_owned(), None)];
    while let Some((dir, inside)) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // It was deleted since, for example by a build.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                tree.unread += 1;
                continue;
            }
        };
        for entry in entries {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            // Does not follow a link.
            let Some(entry) = entry.ok() else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if meta.dev() != start.dev()
                || !meta.is_dir() && meta.nlink() > 1 && !linked.insert(meta.ino())
            {
                continue;
            }
            let mut inside = inside;
            if meta.is_dir() {
                let path = entry.path();
                if others.contains(&path) {
                    continue;
                }
                if inside.is_none() && built(&path) {
                    inside = Some(tree.built.len());
                    let name = path.strip_prefix(root).unwrap_or(&path);
                    tree.built.push((name.to_owned(), 0));
                }
                pending.push((path, inside));
            }
            // What the file takes, which for a sparse one is less than its length.
            let size = meta.blocks() * 512;
            tree.total += size;
            if let Some(i) = inside {
                tree.built[i].1 += size;
            }
        }
    }
    tree.built.sort_by(|a, b| (b.1, &a.0).cmp(&(a.1, &b.0)));
    Some(tree)
}

/// A walk over several worktrees on a thread of its own. Dropping it stops
/// the walk.
pub struct Walk {
    pub count: usize,
    done: Arc<Mutex<Done>>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct Done {
    trees: Vec<Tree>,
    /// How many were looked at, also those that are gone.
    seen: usize,
}

impl Walk {
    pub fn start(roots: Vec<PathBuf>) -> Self {
        let walk = Self {
            count: roots.len(),
            done: Arc::default(),
            stop: Arc::default(),
        };
        let (done, stop) = (walk.done.clone(), walk.stop.clone());
        thread::spawn(move || {
            yield_to_others();
            let all: HashSet<_> = roots.iter().cloned().collect();
            for root in &roots {
                let tree = measure(root, &all, &stop);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let mut done = done.lock().unwrap();
                done.trees.extend(tree);
                done.seen += 1;
            }
        });
        walk
    }

    /// What was finished since the last call, and how many were looked at.
    pub fn take(&self) -> (Vec<Tree>, usize) {
        let mut done = self.done.lock().unwrap();
        (std::mem::take(&mut done.trees), done.seen)
    }
}

impl Drop for Walk {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Let builds and editors go first. On Linux a thread has a priority of its own.
fn yield_to_others() {
    #[cfg(target_os = "linux")]
    // Safety: the call takes numbers only. Zero is the calling thread.
    unsafe {
        nix::libc::setpriority(nix::libc::PRIO_PROCESS, 0, 10);
    }
}

/// The room on the disk that holds `path`, as far as this user can take it.
pub fn space(path: &Path) -> Option<Space> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // Safety: the path ends in NUL, and the call fills the plain structure.
    let info = unsafe {
        let mut info: nix::libc::statvfs = std::mem::zeroed();
        if nix::libc::statvfs(path.as_ptr(), &mut info) != 0 {
            return None;
        }
        info
    };
    // The types of the fields differ between systems.
    #[allow(clippy::unnecessary_cast)]
    let (unit, free, total) = (
        info.f_frsize as u64,
        info.f_bavail as u64,
        info.f_blocks as u64,
    );
    (total > 0).then_some(Space {
        free: free * unit,
        total: total * unit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn write(path: &Path, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; size]).unwrap();
    }

    fn walk(root: &Path, others: &[&Path]) -> Tree {
        let others = others.iter().map(|p| p.to_path_buf()).collect();
        measure(root, &others, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn build_folders_are_told_apart_by_their_tool_and_count_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        write(&root.join("Cargo.toml"), 10);
        write(&root.join("target/debug/app"), 400_000);
        // A second name of the same file, as cargo makes it.
        fs::hard_link(root.join("target/debug/app"), root.join("target/app")).unwrap();
        write(&root.join("web/node_modules/a/node_modules/b/x"), 200_000);
        // A folder that only has the name.
        write(&root.join("docs/target/x"), 100_000);
        let tree = walk(&root, &[]);
        let names: Vec<_> = tree
            .built
            .iter()
            .map(|(p, _)| p.to_str().unwrap())
            .collect();
        assert_eq!(names, ["target", "web/node_modules"]);
        assert!((400_000..500_000).contains(&tree.built[0].1), "{tree:?}");
        assert!((200_000..300_000).contains(&tree.built[1].1), "{tree:?}");
        assert!((700_000..900_000).contains(&tree.total), "{tree:?}");
    }

    #[test]
    fn a_walk_stays_in_its_worktree_and_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (root, inner) = (dir.path().join("repo"), dir.path().join("repo/inner"));
        write(&root.join("a"), 10_000);
        write(&inner.join("b"), 900_000);
        write(&dir.path().join("outside/c"), 900_000);
        symlink(dir.path().join("outside"), root.join("link")).unwrap();
        symlink("..", root.join("loop")).unwrap();
        assert!(walk(&root, &[&root, &inner]).total < 100_000);
        assert!(walk(&root, &[&root]).total > 900_000);
        assert_eq!(
            measure(&root, &HashSet::new(), &AtomicBool::new(true)),
            None
        );
        let gone = measure(
            &dir.path().join("gone"),
            &HashSet::new(),
            &AtomicBool::new(false),
        );
        assert_eq!(gone, None);
    }

    #[test]
    fn a_disk_has_more_room_than_is_free() {
        let space = space(&std::env::temp_dir()).unwrap();
        assert!(space.total >= space.free && space.total > 0);
        assert_eq!(super::space(Path::new("/no/such/folder")), None);
    }
}
