use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub project: PathBuf,
    pub root: PathBuf,
    pub git: bool,
    pub branch: String,
}

/// Expand each directory in argument order, keeping Git's main-first ordering.
pub fn discover(paths: &[PathBuf]) -> Vec<Tree> {
    let mut trees = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if seen.contains(path) || !path.is_dir() {
            continue;
        }
        let listing = Command::new("git")
            .current_dir(path)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .args(["worktree", "list", "--porcelain", "-z"])
            .output();
        let group = listing
            .ok()
            .filter(|output| output.status.success())
            .map(|output| worktrees(&output.stdout))
            .unwrap_or_default();
        if group.is_empty() {
            seen.insert(path.clone());
            trees.push(Tree {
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
                    project: main.clone(),
                    root: main.clone(),
                    git: true,
                    branch: "trunk".into()
                },
                Tree {
                    project: main,
                    root: linked,
                    git: true,
                    branch: "topic/one".into()
                },
                Tree {
                    project: folder.clone(),
                    root: folder,
                    git: false,
                    branch: "folder".into()
                },
                Tree {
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
}
