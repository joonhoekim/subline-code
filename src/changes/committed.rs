use super::{Change, Comparison, Kind, output};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, sync::Arc};

const BASES: [&str; 5] = [
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

fn comparison(root: &Path) -> Option<Comparison> {
    let current_head = output(root, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"]).ok()?;
    let current_head = String::from_utf8_lossy(&current_head);
    let (head, current) = current_head.trim_end().split_once('\n')?;
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
    ];
    args.extend(BASES);
    let bytes = output(root, &args).ok()?;
    let refs = String::from_utf8_lossy(&bytes);
    let lookup = |name: &str| {
        refs.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.split_once(' '))
    };
    let default = BASES.into_iter().find_map(|name| {
        let (tip, target) = lookup(name)?;
        Some((tip, if target.is_empty() { name } else { target }))
    });
    let upstream;
    let (tip, branch) = match default {
        Some((tip, branch)) if branch != current => (tip, branch),
        _ => {
            let args = [
                "rev-parse",
                "@{upstream}",
                "--symbolic-full-name",
                "@{upstream}",
            ];
            upstream = String::from_utf8_lossy(&output(root, &args).ok()?).into_owned();
            upstream.trim_end().split_once('\n')?
        }
    };
    if tip == head {
        return None;
    }
    let base = output(root, &["merge-base", "--", tip, head]).ok()?;
    let base = std::str::from_utf8(&base).ok()?.trim();
    let label = branch
        .strip_prefix("refs/remotes/")
        .or_else(|| branch.strip_prefix("refs/heads/"))?;
    (base != head).then(|| Comparison {
        label: label.into(),
        base: base.into(),
        head: head.into(),
    })
}

pub(super) fn list(root: &Path, prefix: &[u8]) -> Vec<Change> {
    let Some(range) = comparison(root).map(Arc::new) else {
        return Vec::new();
    };
    let args = [
        "diff",
        "--name-status",
        "-z",
        "--find-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        &range.base,
        &range.head,
        "--",
        ".",
    ];
    let Ok(bytes) = output(root, &args) else {
        return Vec::new();
    };
    let mut fields = bytes.split(|&b| b == 0);
    let mut changes = Vec::new();
    while let (Some(status), Some(mut path)) = (fields.next(), fields.next()) {
        let mut from = None;
        // "R090", with the former name first.
        if let [b'R' | b'C', _, ..] = status {
            let Some(to) = fields.next() else { break };
            from = path.strip_prefix(prefix).filter(|_| status[0] == b'R');
            path = to;
        }
        let Some(path) = path.strip_prefix(prefix) else {
            continue;
        };
        changes.push(Change {
            from: from.map(|from| OsStr::from_bytes(from).into()),
            comparison: Some(range.clone()),
            ..Change::new(path, Kind::Committed, &status[..status.len().min(1)])
        });
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(root: &Path, args: &[&str]) -> String {
        String::from_utf8(output(root, args).unwrap())
            .unwrap()
            .trim()
            .into()
    }

    fn repo(branch: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, &["init", "-b", branch]);
        run(root, &["config", "user.name", "Test"]);
        run(root, &["config", "user.email", "test@example.org"]);
        run(root, &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn commit(root: &Path) -> String {
        run(root, &["add", "-A"]);
        run(root, &["commit", "--allow-empty", "-m", "test"]);
        run(root, &["rev-parse", "HEAD"])
    }

    #[test]
    fn detached_head_uses_remote_default_and_only_changes_since_divergence() {
        let dir = repo("main");
        let root = dir.path();
        let sub = root.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("old"), "original").unwrap();
        fs::write(sub.join("edit"), "original").unwrap();
        let base = commit(root);
        fs::write(sub.join("upstream"), "other").unwrap();
        let tip = commit(root);
        let remote = "refs/remotes/origin/trunk";
        run(root, &["update-ref", remote, &tip]);
        run(root, &["symbolic-ref", "refs/remotes/origin/HEAD", remote]);
        run(root, &["checkout", "--detach", &base]);
        fs::rename(sub.join("old"), sub.join("new\nfile")).unwrap();
        fs::write(sub.join("edit"), "modified").unwrap();
        fs::write(root.join("outside"), "outside").unwrap();
        let head = commit(root);
        fs::write(sub.join("dirty"), "untracked").unwrap();
        run(root, &["config", "diff.relative", "true"]);
        let changes = list(&sub, b"sub/");
        let files: Vec<_> = changes
            .iter()
            .map(|c| (c.status.as_str(), c.key.path.as_path()))
            .collect();
        assert_eq!(
            files,
            [("M", Path::new("edit")), ("R", Path::new("new\nfile"))]
        );
        assert_eq!(changes[1].from.as_deref(), Some(Path::new("old")));
        let range = changes[0].comparison.as_ref().unwrap();
        assert_eq!(range.label, "origin/trunk");
        assert_eq!(range.base, base);
        assert_eq!(range.head, head);
    }

    #[test]
    fn uses_upstream_on_main_or_without_defaults_and_prefers_local_main_on_topic() {
        let dir = repo("main");
        let root = dir.path();
        assert!(list(root, b"").is_empty());
        commit(root);
        run(root, &["branch", "tracked"]);
        fs::write(root.join("one"), "one").unwrap();
        commit(root);
        run(root, &["branch", "--set-upstream-to=tracked"]);
        assert_eq!(comparison(root).unwrap().label, "tracked");
        run(root, &["checkout", "-b", "topic"]);
        run(root, &["branch", "--set-upstream-to=tracked"]);
        fs::write(root.join("two"), "two").unwrap();
        commit(root);
        assert_eq!(comparison(root).unwrap().label, "main");
        run(root, &["branch", "-m", "main", "other"]);
        assert_eq!(comparison(root).unwrap().label, "tracked");
        run(root, &["branch", "--unset-upstream"]);
        assert!(list(root, b"").is_empty());
        run(
            root,
            &["update-ref", "refs/remotes/origin/master", "tracked"],
        );
        assert_eq!(comparison(root).unwrap().label, "origin/master");
        run(root, &["checkout", "--orphan", "unrelated"]);
        commit(root);
        assert!(list(root, b"").is_empty());
    }
}
