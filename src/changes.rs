use std::{
    ffi::OsStr,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: PathBuf,
    pub status: String,
}

fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    // An inherited index or checkout must not override the selected worktree.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(root).stdin(Stdio::null()).args([
        "--no-optional-locks",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
    ]);
    cmd
}

fn output(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = git(root).args(args).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .replace(char::is_control, "�"));
    }
    Ok(out.stdout)
}

pub fn list(root: &Path) -> Result<Vec<Change>, String> {
    // Porcelain paths always start at the repository root, even for a subdirectory.
    let prefix = output(root, &["rev-parse", "--show-prefix"])?;
    let prefix = prefix.strip_suffix(b"\n").unwrap_or(&prefix);
    let bytes = output(
        root,
        &["status", "--porcelain=v1", "-z", "-uall", "--", "."],
    )?;
    let mut records = bytes.split(|&b| b == 0);
    let mut changes = Vec::new();
    while let Some(record) = records.next().filter(|r| !r.is_empty()) {
        let [x, y, b' ', path @ ..] = record else {
            return Err("Invalid git status record".into());
        };
        // With -z the destination comes first, followed by the source without XY.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            records.next();
        }
        let path = path.strip_prefix(prefix).ok_or("Path outside project")?;
        changes.push(Change {
            path: OsStr::from_bytes(path).into(),
            status: String::from_utf8_lossy(&record[..2]).into_owned(),
        });
    }
    Ok(changes)
}

pub fn diff(root: &Path, change: &Change) -> Result<Vec<String>, String> {
    let path = &change.path;
    if path.as_os_str().is_empty() || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("Expected a relative file path".into());
    }
    let mut lines = Vec::new();
    if change.status == "??" {
        // --no-index accepts filesystem paths and can recurse into directories.
        let file = root.join(path);
        let kind = file
            .symlink_metadata()
            .map_err(|e| e.to_string())?
            .file_type();
        if !(kind.is_file() || kind.is_symlink())
            || !file
                .parent()
                .unwrap()
                .canonicalize()
                .map_err(|e| e.to_string())?
                .starts_with(root.canonicalize().map_err(|e| e.to_string())?)
        {
            return Err("Expected a file in the project".into());
        }
        let name = if path == Path::new("-") {
            Path::new("./-")
        } else {
            path
        };
        patch(root, name, &["--no-index", "--", "/dev/null"], &mut lines)?;
    } else if let [x, y] = change.status.as_bytes() {
        if *x != b' ' {
            patch(root, path, &["--cached", "--"], &mut lines)?;
        }
        if *y != b' ' {
            patch(root, path, &["--"], &mut lines)?;
        }
    }
    Ok(lines)
}

fn patch(root: &Path, path: &Path, args: &[&str], lines: &mut Vec<String>) -> Result<(), String> {
    const LIMIT: usize = 256 * 1024;
    let mut cmd = git(root);
    cmd.args([
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--patch",
    ]);
    let mut child = cmd
        .args(args)
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes);
    let truncated = bytes.len() > LIMIT;
    if truncated || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    read.map_err(|e| e.to_string())?;
    let different = args.contains(&"--no-index") && status.code() == Some(1);
    if !truncated && !status.success() && !different {
        return Err(format!("git diff failed ({status})"));
    }
    bytes.truncate(LIMIT);
    let text = String::from_utf8_lossy(&bytes);
    let mut rows = text.lines();
    lines.extend(
        rows.by_ref()
            .take(8192)
            .map(|s| s.replace('\t', "    ").replace(char::is_control, "�")),
    );
    if truncated || rows.next().is_some() {
        lines.push("… Diff truncated".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn staged_and_worktree_diffs_are_separate_and_literal() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().join("sub");
        fs::create_dir(&root).unwrap();
        output(repo.path(), &["init", "-q"]).unwrap();
        fs::write(root.join("*"), "staged\n").unwrap();
        fs::write(root.join("other"), "unrelated\n").unwrap();
        output(&root, &["add", "--", "*", "other"]).unwrap();
        fs::write(root.join("*"), "edited\n").unwrap();
        fs::remove_file(root.join("other")).unwrap();
        output(&root, &["config", "diff.external", "false"]).unwrap();
        let changes = list(&root).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].status, "AM");
        assert_eq!(changes[0].path, Path::new("*"));
        let patch = diff(&root, &changes[0]).unwrap();
        for line in ["+staged", "-staged", "+edited"] {
            assert!(patch.iter().any(|s| s == line));
        }
        assert!(!patch.iter().any(|s| s.contains("unrelated")));
        assert_eq!(changes[1].status, "AD");
        assert!(
            diff(&root, &changes[1])
                .unwrap()
                .iter()
                .any(|s| s == "-unrelated")
        );
    }

    #[test]
    fn untracked_paths_round_trip_and_content_is_safe_and_bounded() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        output(root, &["init", "-q"]).unwrap();
        fs::create_dir(root.join("dir")).unwrap();
        let path = Path::new(OsStr::from_bytes(b"dir/a b\n\xff"));
        fs::write(
            root.join(path),
            format!("hello\x1b[31m\n{}", "x".repeat(600_000)),
        )
        .unwrap();
        let changes = list(root).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, path);
        assert_eq!(changes[0].status, "??");
        let patch = diff(root, &changes[0]).unwrap();
        assert!(patch.iter().any(|s| s.starts_with("+hello")));
        assert!(patch.iter().all(|s| !s.contains(char::is_control)));
        assert_eq!(patch.last().unwrap(), "… Diff truncated");
    }
}
