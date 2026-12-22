pub mod act;
pub mod base;
pub mod child;
pub mod commit;
mod committed;
pub mod filter;
pub mod follow;
pub mod load;
pub mod marks;
pub mod measure;
pub mod output;
pub mod patch;
pub mod path;
pub mod repo;
pub mod stream;
pub mod view;
pub mod words;

use crate::branch::status::{self, Status};
use crate::notes::Side;
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Kind {
    Conflicts,
    Changes,
    Staged,
    Committed,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Changes => "Changes",
            Self::Staged => "Staged",
            Self::Committed => "Committed",
        }
    }
}

// A path can have a different patch in each section of one checkout.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub path: PathBuf,
    pub kind: Kind,
}

#[cfg(test)]
impl From<&str> for Key {
    fn from(path: &str) -> Self {
        Self {
            path: path.into(),
            kind: Kind::Changes,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Comparison {
    pub label: String,
    base: String,
    head: String,
}

impl Comparison {
    /// The commit on one side.
    pub fn revision(&self, side: Side) -> &str {
        match side {
            Side::Old => &self.base,
            Side::New => &self.head,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub key: Key,
    pub status: String,
    /// The name before a rename.
    pub from: Option<PathBuf>,
    /// Added and removed lines. None until they are counted, and for a file
    /// without lines.
    pub lines: Option<(u32, u32)>,
    pub comparison: Option<Arc<Comparison>>,
}

impl Change {
    fn new(path: &[u8], kind: Kind, status: &[u8]) -> Self {
        Self {
            key: Key {
                path: OsStr::from_bytes(path).into(),
                kind,
            },
            status: String::from_utf8_lossy(status).into_owned(),
            from: None,
            lines: None,
            comparison: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub items: Vec<Change>,
    pub groups: Vec<Group>,
    /// The branch of the worktree, when it is a checkout itself.
    pub branch: Option<Status>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub dir: PathBuf,
    pub range: std::ops::Range<usize>,
    pub error: Option<String>,
    pub branch: Option<Status>,
    checkout: Option<Checkout>,
}

// A different repository can take the same name between status and diff.
#[derive(Clone, Debug, PartialEq)]
struct Checkout {
    directory: (u64, u64),
    marker: (u64, u64),
    git_dir: Vec<u8>,
}

fn checkout(root: &Path, dir: &Path) -> Result<Checkout, String> {
    if dir.file_name() != Some(dir.as_os_str()) {
        return Err("Expected a child directory".into());
    }
    let child = root.join(dir);
    let directory = child.symlink_metadata().map_err(|e| e.to_string())?;
    if !directory.is_dir() {
        return Err("Expected a child directory".into());
    }
    let marker = child
        .join(".git")
        .symlink_metadata()
        .map_err(|e| e.to_string())?;
    if !(marker.is_file() || marker.is_dir()) {
        return Err("Invalid Git checkout".into());
    }
    // Git discovery can skip a broken marker and find a parent repository.
    let info = output(
        &child,
        &["rev-parse", "--show-prefix", "--absolute-git-dir"],
    )?;
    let git_dir = info.strip_prefix(b"\n").ok_or("Expected a checkout root")?;
    Ok(Checkout {
        directory: (directory.dev(), directory.ino()),
        marker: (marker.dev(), marker.ino()),
        git_dir: git_dir.to_vec(),
    })
}

pub fn scan(root: &Path, children: Option<&[PathBuf]>) -> Report {
    let mut report = Report::default();
    let Some(children) = children else {
        match list(root) {
            Ok(items) => report.items = items,
            Err(error) => report.error = Some(error),
        }
        report.branch = status::read(root);
        return report;
    };
    if children.is_empty() {
        report.error = Some("No Git repositories".into());
    }
    for dir in children {
        let start = report.items.len();
        let result = checkout(root, dir).and_then(|id| {
            for mut item in list_with_prefix(&root.join(dir), b"")? {
                item.key.path = dir.join(item.key.path);
                item.from = item.from.map(|from| dir.join(from));
                report.items.push(item);
            }
            Ok(id)
        });
        let (checkout, error) = match result {
            Ok(id) => (Some(id), None),
            Err(error) => (None, Some(error)),
        };
        report.groups.push(Group {
            dir: dir.clone(),
            range: start..report.items.len(),
            branch: checkout
                .as_ref()
                .and_then(|_| status::read(&root.join(dir))),
            error,
            checkout,
        });
    }
    report
}

impl Report {
    // Each checkout's entries are ordered by section. Skip a whole section
    // at once so drawing a large working tree only visits visible files.
    pub fn sections(
        &self,
        mut range: std::ops::Range<usize>,
    ) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        std::iter::from_fn(move || {
            let items = &self.items[range.clone()];
            let kind = items.first()?.key.kind;
            let start = range.start;
            range.start += items.partition_point(|c| c.key.kind == kind);
            Some(start..range.start)
        })
    }
}

pub fn git(root: &Path) -> Command {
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
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .current_dir(root)
        .stdin(Stdio::null())
        .args([
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
        ]);
    cmd
}

pub fn output(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = git(root).args(args).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .replace(char::is_control, "�"));
    }
    Ok(out.stdout)
}

fn list(root: &Path) -> Result<Vec<Change>, String> {
    // Porcelain paths always start at the repository root, even for a subdirectory.
    let prefix = output(root, &["rev-parse", "--show-prefix"])?;
    let prefix = prefix.strip_suffix(b"\n").unwrap_or(&prefix);
    list_with_prefix(root, prefix)
}

fn list_with_prefix(root: &Path, prefix: &[u8]) -> Result<Vec<Change>, String> {
    let bytes = output(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "-uall",
            "--find-renames",
            "--",
            ".",
        ],
    )?;
    let mut records = bytes.split(|&b| b == 0);
    let mut changes = Vec::new();
    while let Some(record) = records.next().filter(|r| !r.is_empty()) {
        let [x, y, b' ', path @ ..] = record else {
            return Err("Invalid git status record".into());
        };
        let path = path.strip_prefix(prefix).ok_or("Path outside project")?;
        let renamed = [*x, *y].iter().any(|s| b"RC".contains(s));
        let from = renamed.then(|| records.next()).flatten();
        let from = from.and_then(|from| from.strip_prefix(prefix));
        let mut add = |kind, status: &[u8]| {
            let from = from.filter(|_| status == b"R");
            changes.push(Change {
                from: from.map(|from| OsStr::from_bytes(from).into()),
                ..Change::new(path, kind, status)
            });
        };
        match &record[..2] {
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU" => {
                add(Kind::Conflicts, &record[..2])
            }
            b"??" => add(Kind::Changes, b"??"),
            _ => {
                if *y != b' ' {
                    add(Kind::Changes, &[*y]);
                }
                if *x != b' ' {
                    add(Kind::Staged, &[*x]);
                }
            }
        }
    }
    changes.sort_by_key(|c| c.key.kind);
    changes.extend(committed::list(root, prefix));
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn grouped_changes_keep_order_clean_groups_and_scoped_errors() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(
            scan(root, Some(&[])).error.as_deref(),
            Some("No Git repositories")
        );
        let children = [
            PathBuf::from("z"),
            "clean".into(),
            "missing".into(),
            // macOS rejects ill-formed UTF-8 at creation time.
            #[cfg(target_os = "macos")]
            PathBuf::from("a中"),
            #[cfg(not(target_os = "macos"))]
            PathBuf::from(OsStr::from_bytes(b"a\xff")),
        ];
        for i in [0, 1, 3] {
            let repo = root.join(&children[i]);
            fs::create_dir(&repo).unwrap();
            output(&repo, &["init", "-q"]).unwrap();
            if i != 1 {
                fs::write(repo.join("same"), format!("{i}\n")).unwrap();
            }
        }
        let report = scan(root, Some(&children));
        assert_eq!(report.error, None);
        assert_eq!(report.items.len(), 2);
        assert_eq!(report.groups.len(), 4);
        assert_eq!(report.groups[1].error, None);
        assert!(report.groups[2].error.is_some());
        for (i, range) in [0..1, 1..1, 1..1, 1..2].into_iter().enumerate() {
            assert_eq!(report.groups[i].dir, children[i]);
            assert_eq!(report.groups[i].range, range);
        }
        for (index, i) in [(0, 0), (1, 3)] {
            let path = children[i].join("same");
            assert_eq!(report.items[index].key.path, path);
            assert!(
                report
                    .diff(root, &report.items[index].key)
                    .unwrap()
                    .contains(&format!("+{i}"))
            );
        }
        assert_eq!(
            report.diff(root, &"z/gone".into()),
            Err("No remaining changes".into())
        );
    }

    #[test]
    fn child_must_remain_the_same_checkout() {
        use std::os::unix::fs::symlink;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        output(root, &["init", "-q"]).unwrap();
        let child = root.join("repo");
        for dir in [&child, &root.join("other")] {
            fs::create_dir(dir).unwrap();
            output(dir, &["init", "-q"]).unwrap();
            fs::write(dir.join("file"), "text").unwrap();
        }
        symlink(&child, root.join("alias")).unwrap();
        let invalid = scan(
            root,
            Some(&[
                "alias".into(),
                "../repo".into(),
                child.clone(),
                "repo/.".into(),
            ]),
        );
        assert!(invalid.groups.iter().all(|g| g.error.is_some()));
        let children = [PathBuf::from("repo")];
        let report = scan(root, Some(&children));
        let path = &"repo/file".into();
        assert!(report.diff(root, path).is_ok());
        assert!(report.diff(root, &"repo/../other/file".into()).is_err());
        fs::rename(child.join(".git"), root.join("saved")).unwrap();
        assert!(report.diff(root, path).is_err());
        assert!(scan(root, Some(&children)).groups[0].error.is_some());
        fs::rename(&child, root.join("old")).unwrap();
        symlink(root.join("other"), &child).unwrap();
        assert!(report.diff(root, path).is_err());
        fs::remove_file(&child).unwrap();
        fs::rename(root.join("other"), &child).unwrap();
        assert!(report.diff(root, path).is_err());
    }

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
        let report = scan(&root, None);
        assert!(report.groups.is_empty());
        assert_eq!(report.error, None);
        let changes = &report.items;
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].status, "M");
        assert_eq!(changes[0].key.path, Path::new("*"));
        let patch = report.diff(&root, &"*".into()).unwrap();
        for line in ["-staged", "+edited"] {
            assert!(patch.iter().any(|s| s == line));
        }
        assert!(!patch.iter().any(|s| s == "+staged"));
        assert_eq!(changes[2].key.kind, Kind::Staged);
        let staged = report.diff(&root, &changes[2].key).unwrap();
        assert!(staged.iter().any(|s| s == "+staged"));
        assert!(!staged.iter().any(|s| s == "+edited"));
        assert!(!patch.iter().any(|s| s.contains("unrelated")));
        assert_eq!(changes[1].status, "D");
        assert!(
            report
                .diff(&root, &changes[1].key)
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
        #[cfg(target_os = "macos")]
        let path = Path::new("dir/a b\n中");
        #[cfg(not(target_os = "macos"))]
        let path = Path::new(OsStr::from_bytes(b"dir/a b\n\xff"));
        fs::write(
            root.join(path),
            format!("hello\x1b[31m\n{}", "x\n".repeat(210_000)),
        )
        .unwrap();
        let changes = list(root).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].key.path, path);
        assert_eq!(changes[0].status, "??");
        let report = scan(root, None);
        let target = load::Target::File(changes[0].key.clone());
        let patch = report
            .load(root, &target, &Default::default(), None)
            .unwrap()
            .unwrap()
            .patch;
        let text = patch.text();
        assert!(text[0].starts_with("+hello"));
        assert!(text.iter().all(|s| !s.contains(char::is_control)));
        assert!(patch.truncated);
        assert_eq!(text.len(), 200_000);
    }
}
