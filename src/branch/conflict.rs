//! Files in conflict, and taking one side of them.
use super::operation::Operation;
use crate::changes::repo;
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Ours and theirs, as Git counts them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    First,
    Second,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    /// From the root of the repository.
    pub path: PathBuf,
    /// Whether the common ancestor and each side have the file.
    pub stages: [bool; 3],
    /// The commit of each side when the path is a submodule there.
    pub modules: [Option<String>; 2],
}

impl Conflict {
    /// `fields` are those of an unmerged entry of `git status --porcelain=v2`.
    pub fn parse(fields: &[&[u8]], path: PathBuf) -> Option<Self> {
        let [_, code, _, _, ours, theirs, _, _, first, second, _] = fields else {
            return None;
        };
        let module = |mode: &[u8], id: &[u8]| {
            (mode == b"160000").then(|| String::from_utf8_lossy(id).into_owned())
        };
        let stages = match *code {
            b"DD" => [true, false, false],
            b"AU" => [false, true, false],
            b"UA" => [false, false, true],
            b"UD" => [true, true, false],
            b"DU" => [true, false, true],
            b"AA" => [false, true, true],
            b"UU" => [true, true, true],
            _ => return None,
        };
        Some(Self {
            path,
            stages,
            modules: [module(ours, first), module(theirs, second)],
        })
    }

    pub fn has(&self, side: Side) -> bool {
        self.stages[1 + side as usize]
    }

    pub fn describe(&self, sides: &[String; 2]) -> String {
        let [a, b] = sides;
        match self.stages {
            [true, false, false] => "deleted on both".into(),
            [false, true, false] => format!("only on {a}"),
            [false, false, true] => format!("only on {b}"),
            [_, true, false] => format!("deleted on {b}"),
            [_, false, true] => format!("deleted on {a}"),
            [false, ..] => "added on both".into(),
            _ => "changed on both".into(),
        }
    }
}

/// What the two sides are called when no operation is in progress, such as
/// after a stash was applied.
pub fn sides(operation: Option<&Operation>, branch: Option<&str>) -> [String; 2] {
    match operation {
        Some(operation) => operation.sides.clone(),
        None => [branch.unwrap_or("HEAD").into(), "the applied change".into()],
    }
}

/// Write one side's version and mark the file as resolved. Without a version
/// on that side the file goes.
pub fn take(root: &Path, conflict: &Conflict, side: Side) -> Result<(), repo::Failure> {
    let top = repo::read(root, &["rev-parse", "--show-toplevel"])?;
    let top = top.strip_suffix(b"\n").unwrap_or(&top);
    let top = PathBuf::from(std::ffi::OsStr::from_bytes(top));
    // Checking out and adding a submodule would record the commit that is
    // checked out in it, whatever side was asked for. Its folder stays.
    if let Some(any) = conflict.modules.iter().flatten().next() {
        let path = conflict.path.as_os_str().as_bytes();
        match &conflict.modules[side as usize] {
            Some(id) => return entry(&top, &format!("160000 {id}"), id.len(), path),
            None if !conflict.has(side) => return entry(&top, "", any.len(), path),
            None => {}
        }
    }
    if !conflict.has(side) {
        return literal(&top, &["rm", "--quiet", "--force"], &conflict.path);
    }
    let which = match side {
        Side::First => "--ours",
        Side::Second => "--theirs",
    };
    literal(&top, &["checkout", "--quiet", which], &conflict.path)?;
    literal(&top, &["add", "--force"], &conflict.path)
}

/// Replace all entries of a path in the index with one, or with none.
fn entry(top: &Path, new: &str, digits: usize, path: &[u8]) -> Result<(), repo::Failure> {
    let mut list = format!("0 {}\t", "0".repeat(digits)).into_bytes();
    list.extend(path);
    list.push(0);
    if !new.is_empty() {
        list.extend(new.as_bytes());
        list.push(b'\t');
        list.extend(path);
        list.push(0);
    }
    repo::update(top, &["update-index", "-z", "--index-info"], &list)
}

fn literal(top: &Path, args: &[&str], path: &Path) -> Result<(), repo::Failure> {
    let mut list = path.as_os_str().as_bytes().to_vec();
    list.push(0);
    let mut all = vec!["--literal-pathspecs"];
    all.extend(args);
    all.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    repo::update(top, &all, &list)
}
