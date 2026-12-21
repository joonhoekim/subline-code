//! Find projects under a selected directory without modifying the shared list.
use crate::projects;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

const MAX_DEPTH: usize = 8;

fn excluded(name: &OsStr) -> bool {
    let name = name.as_bytes();
    name.starts_with(b".")
        || matches!(
            name,
            b"node_modules" | b"target" | b"build" | b"dist" | b"vendor" | b"__pycache__" | b"CVS"
        )
}

fn has_marker(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(".git")).is_ok_and(|m| m.is_dir() || m.is_file())
}

/// Only inspect immediate children. Git validates these candidates on discovery.
pub fn checkouts(root: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            !excluded(&entry.file_name()) && entry.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|entry| entry.path())
        .filter(|dir| has_marker(dir))
}

/// Git files can represent linked worktrees, submodules or a separate Git directory.
/// Ask Git about the enclosing project before resolving the main checkout.
fn project(dir: &Path) -> io::Result<Option<PathBuf>> {
    let result = Command::new("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .args([
            "-c",
            "core.fsmonitor=false",
            "rev-parse",
            "--show-superproject-working-tree",
            "--is-inside-work-tree",
        ])
        .output()?;
    if !result.status.success() || result.stdout != b"true\n" {
        return Ok(None);
    }
    Ok(projects::direct(&[dir.to_owned()])
        .into_iter()
        .find(|tree| tree.git && tree.root == dir)
        .map(|tree| tree.project))
}

pub fn scan(root: &Path, cancel: &AtomicBool) -> io::Result<Vec<PathBuf>> {
    let mut found = BTreeSet::new();
    let mut pending = vec![(root.canonicalize()?, 0)];
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Ok(())
        }
    };
    while let Some((dir, depth)) = pending.pop() {
        check()?;
        if has_marker(&dir) {
            if let Some(main) = project(&dir)? {
                found.insert(main);
            }
            // Only search inside a repository when the user selected it directly.
            if depth != 0 {
                continue;
            }
        }
        if depth == MAX_DEPTH {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if depth == 0 => return Err(e),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            check()?;
            if entry.file_type().is_ok_and(|t| t.is_dir()) && !excluded(&entry.file_name()) {
                pending.push((entry.path(), depth + 1));
            }
        }
    }
    check()?;
    Ok(found.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn git(dir: &Path, args: &[&str]) {
        let result = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn projects_under(root: &Path) -> Vec<PathBuf> {
        scan(root, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn validates_checkouts_and_stops_at_nested_repositories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        git(&root, &["init", "z"]);
        git(&root, &["init", "a/group/repo"]);
        git(&root, &["init", "z/inner"]);
        fs::create_dir_all(root.join("invalid/.git")).unwrap();
        fs::create_dir_all(root.join("z/invalid/.git")).unwrap();
        assert_eq!(
            projects_under(&root),
            [root.join("a/group/repo"), root.join("z")]
        );
        assert_eq!(
            projects_under(&root.join("z")),
            [root.join("z"), root.join("z/inner")]
        );
    }

    #[test]
    fn linked_worktrees_resolve_to_one_project_and_submodules_stay_inside_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let main = root.join("main");
        git(&root, &["init", "-b", "main", "main"]);
        git(
            &main,
            &["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
        );
        git(&main, &["worktree", "add", "-b", "topic", "../other/topic"]);
        git(
            &main,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "../main",
                "child",
            ],
        );
        assert_eq!(projects_under(&main), std::slice::from_ref(&main));
        assert_eq!(
            projects_under(&root.join("other")),
            std::slice::from_ref(&main)
        );
        assert_eq!(projects_under(&root), [main]);
    }

    #[test]
    fn skips_hidden_build_and_linked_directories_and_honours_the_depth_limit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        git(&root, &["init", "outside"]);
        for name in [".hidden", "target", "vendor", "node_modules"] {
            git(&root, &["init", &format!("scan/{name}/unused")]);
        }
        let scan = root.join("scan");
        symlink(&root, scan.join("loop")).unwrap();
        symlink(root.join("outside"), scan.join("shortcut")).unwrap();
        let parent = "dir/".repeat(MAX_DEPTH - 1);
        git(&scan, &["init", &format!("{parent}included")]);
        git(&scan, &["init", &format!("{parent}more/excluded")]);
        assert_eq!(projects_under(&scan), [scan.join(parent).join("included")]);
    }

    #[test]
    fn distinguishes_empty_cancelled_and_missing_roots() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(projects_under(temp.path()), Vec::<PathBuf>::new());
        let cancel = AtomicBool::new(true);
        assert_eq!(
            scan(temp.path(), &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        cancel.store(false, Ordering::Relaxed);
        assert_eq!(
            scan(&temp.path().join("missing"), &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }
}
