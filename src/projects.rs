use crate::discovery;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    /// The containing folder in the workspace, independent of Git ownership.
    pub folder: Option<PathBuf>,
    pub project: PathBuf,
    pub root: PathBuf,
    pub git: bool,
    pub branch: String,
}

/// A folder remains a selectable root even when it contains Git checkouts.
pub fn discover(paths: &[PathBuf]) -> Vec<Tree> {
    group(direct(paths))
}

/// Registered paths already identify project roots. A folder chosen inside a
/// checkout must remain selectable when the workspace is reopened.
pub fn registered(paths: &[PathBuf]) -> Vec<Tree> {
    group(roots(paths, true))
}

fn group(mut trees: Vec<Tree>) -> Vec<Tree> {
    let candidates: BTreeSet<_> = trees
        .iter()
        .filter(|t| !t.git)
        .flat_map(|t| discovery::checkouts(&t.root))
        .collect();
    if candidates.is_empty() {
        return trees;
    }

    let mut seen: HashSet<_> = trees.iter().map(|t| t.root.clone()).collect();
    for path in &candidates {
        if !seen.contains(path) {
            let group = git_worktrees(path);
            if group.iter().any(|t| &t.root == path) {
                trees.extend(group.into_iter().filter(|t| seen.insert(t.root.clone())));
            }
        }
    }

    // A linked checkout may be the only child here. Prefer the main checkout's
    // folder when both are visible, and keep all its worktrees together.
    let mut owners = HashMap::new();
    for tree in &trees {
        if tree.git && candidates.contains(&tree.root) {
            owners
                .entry(tree.project.clone())
                .or_insert_with(|| tree.root.parent().unwrap().to_owned());
        }
    }
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut top = Vec::new();
    for mut tree in trees {
        if let Some(folder) = owners.get(&tree.project) {
            tree.folder = Some(folder.clone());
            children.entry(folder).or_default().push(tree);
        } else {
            top.push(tree);
        }
    }
    let mut result = Vec::new();
    for tree in top {
        let group = children.remove(&tree.root);
        result.push(tree);
        if let Some(mut group) = group {
            group.sort_by(|a, b| a.project.cmp(&b.project));
            result.extend(group);
        }
    }
    result
}

/// Resolve only the given directories, keeping Git's main-first ordering.
pub fn direct(paths: &[PathBuf]) -> Vec<Tree> {
    roots(paths, false)
}

pub fn is_checkout(path: &Path) -> bool {
    path.join(".git").exists() || (path.join("HEAD").is_file() && path.join("objects").is_dir())
}

fn roots(paths: &[PathBuf], registered: bool) -> Vec<Tree> {
    let mut trees = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if seen.contains(path) || !path.is_dir() {
            continue;
        }
        let group = if registered && !is_checkout(path) {
            Vec::new()
        } else {
            git_worktrees(path)
        };
        if group.is_empty() {
            seen.insert(path.clone());
            trees.push(Tree {
                folder: None,
                project: path.clone(),
                root: path.clone(),
                git: false,
                branch: "folder".into(),
            });
        } else {
            trees.extend(
                group
                    .into_iter()
                    .filter(|tree| seen.insert(tree.root.clone())),
            );
        }
    }
    trees
}

fn git_worktrees(path: &Path) -> Vec<Tree> {
    Command::new("git")
        .current_dir(path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args([
            "-c",
            "core.fsmonitor=false",
            "worktree",
            "list",
            "--porcelain",
            "-z",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| worktrees(&output.stdout))
        .unwrap_or_default()
}

fn worktrees(listing: &[u8]) -> Vec<Tree> {
    let mut trees = Vec::new();
    let mut project = None;
    let mut fields = listing.split(|&byte| byte == 0);
    while let Some(path) = fields
        .next()
        .and_then(|field| field.strip_prefix(b"worktree "))
    {
        let mut branch = None;
        let mut head = None;
        let mut skip = false;
        for field in fields.by_ref().take_while(|field| !field.is_empty()) {
            if let Some(name) = field.strip_prefix(b"branch refs/heads/") {
                branch = Some(name);
            } else if let Some(hash) = field.strip_prefix(b"HEAD ") {
                head = hash.get(..7);
            } else if field == b"bare" || field.starts_with(b"prunable") {
                skip = true;
            }
        }
        let Some(root) = canonical_root(path) else {
            continue;
        };
        // A bare repository can own linked worktrees without a checkout of its own.
        let project = project.get_or_insert_with(|| root.clone());
        if skip || !root.join(".git").exists() {
            continue;
        }
        if let Some(label) = branch.or(head) {
            trees.push(Tree {
                folder: None,
                project: project.clone(),
                root,
                git: true,
                branch: String::from_utf8_lossy(label).into_owned(),
            });
        }
    }
    trees
}

fn canonical_root(bytes: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    let path = {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        Path::new(OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = Path::new(std::str::from_utf8(bytes).ok()?);
    path.canonicalize().ok()
}

/// Without Git every repository opens as a plain folder, which looks like a
/// fault of the repository.
pub fn git_missing() -> bool {
    missing(std::env::var_os("PATH").as_deref())
}

fn missing(path: Option<&std::ffi::OsStr>) -> bool {
    !path
        .into_iter()
        .flat_map(std::env::split_paths)
        .any(|dir| dir.join("git").is_file())
}

/// What a command says about a folder that is no checkout.
pub fn no_checkout() -> &'static str {
    if git_missing() {
        "git is not on PATH"
    } else {
        "A Git checkout is required"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn folder_groups_each_project_once_including_external_and_sibling_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let folder = base.join("workspace");
        let main = folder.join("backend");
        let linked = folder.join("a-topic");
        let external = base.join("outside");
        let other = folder.join("frontend");
        git(&base, &["init", "-b", "main", "workspace/backend"]);
        git(&base, &["init", "workspace/frontend"]);
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
        );
        git(&main, &["worktree", "add", "--detach", "../a-topic"]);
        git(&main, &["worktree", "add", "--detach", "../../outside"]);

        let trees = discover(std::slice::from_ref(&folder));
        assert_eq!(trees.len(), 5);
        assert_eq!(trees[0].root, folder);
        assert!(!trees[0].git);
        assert_eq!(trees[0].folder, None);
        assert_eq!(trees[1].root, main);
        assert!(trees[1..4].iter().all(|t| t.project == main));
        assert!(trees.iter().any(|t| t.root == linked));
        assert!(trees.iter().any(|t| t.root == external));
        assert_eq!(trees[4].root, other);
        assert!(
            trees[1..]
                .iter()
                .all(|t| t.folder.as_ref() == Some(&folder))
        );
        assert_eq!(discover(&[other, linked, folder.clone(), main]), trees);
        assert_eq!(direct(&[folder]), trees[..1]);
    }

    #[test]
    fn linked_child_alone_brings_in_its_main_project() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let folder = base.join("folder");
        let main = base.join("main");
        git(&base, &["init", "-b", "main", "main"]);
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
        );
        git(&main, &["worktree", "add", "--detach", "../folder/topic"]);
        let trees = discover(&[folder.clone(), main.clone()]);
        assert_eq!(trees.len(), 3);
        assert_eq!(trees[1].root, main);
        assert_eq!(trees[2].root, folder.join("topic"));
        assert!(
            trees[1..]
                .iter()
                .all(|t| t.folder.as_ref() == Some(&folder))
        );
    }

    #[test]
    fn folder_only_includes_valid_immediate_checkouts() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let folder = base.join("workspace");
        for name in ["visible", "visible/inner", ".hidden", "build", "deep/child"] {
            git(&base, &["init", &format!("workspace/{name}")]);
        }
        fs::create_dir_all(folder.join("invalid/.git")).unwrap();
        std::os::unix::fs::symlink(folder.join("deep/child"), folder.join("alias")).unwrap();
        let trees = discover(std::slice::from_ref(&folder));
        assert_eq!(trees.len(), 2);
        assert_eq!(trees[1].root, folder.join("visible"));
    }

    #[test]
    fn groups_nested_and_repeated_arguments_in_first_seen_order() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let main = base.join("main");
        let linked = base.join("feature tree\nsecond line");
        let nested = linked.join("src");
        let folder = base.join("folder");
        let other = base.join("other");
        fs::create_dir(&folder).unwrap();
        git(&base, &["init", "-b", "trunk", "main"]);
        git(&base, &["init", "-b", "new", "other"]);
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
        );
        git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "topic/one",
                linked.to_str().unwrap(),
            ],
        );
        fs::create_dir(&nested).unwrap();

        let trees = discover(&[
            nested,
            folder.clone(),
            other.clone(),
            main.clone(),
            linked.clone(),
            folder.clone(),
        ]);
        assert_eq!(
            trees,
            vec![
                Tree {
                    folder: None,
                    project: main.clone(),
                    root: main.clone(),
                    git: true,
                    branch: "trunk".into()
                },
                Tree {
                    folder: None,
                    project: main,
                    root: linked,
                    git: true,
                    branch: "topic/one".into()
                },
                Tree {
                    folder: None,
                    project: folder.clone(),
                    root: folder,
                    git: false,
                    branch: "folder".into()
                },
                Tree {
                    folder: None,
                    project: other.clone(),
                    root: other,
                    git: true,
                    branch: "new".into()
                },
            ]
        );
    }

    #[test]
    fn includes_detached_worktrees_and_skips_stale_entries() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        git(&base, &["init", "-b", "main", "repo"]);
        let main = base.join("repo");
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
        );
        let hash = git(&main, &["rev-parse", "HEAD"]);
        git(&main, &["worktree", "add", "--detach", "../stale"]);
        git(&main, &["worktree", "add", "--detach", "../live"]);
        fs::remove_dir_all(base.join("stale")).unwrap();
        let trees = discover(std::slice::from_ref(&main));
        assert_eq!(trees.len(), 2);
        assert_eq!(trees[0].root, main);
        assert_eq!(trees[1].project, main);
        assert_eq!(trees[1].root, base.join("live"));
        assert_eq!(trees[1].branch, &hash[..7]);
    }

    #[test]
    fn git_is_looked_for_in_every_folder_of_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let (empty, bin) = (dir.path().join("empty"), dir.path().join("bin"));
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("git"), "").unwrap();
        let path = |dirs: &[&PathBuf]| std::env::join_paths(dirs).unwrap();
        assert!(!missing(Some(&path(&[&empty, &bin]))));
        assert!(missing(Some(&path(&[&empty]))));
        assert!(missing(None));
    }
}
