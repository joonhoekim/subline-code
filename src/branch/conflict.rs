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
}

impl Conflict {
    pub fn parse(code: &[u8], path: PathBuf) -> Option<Self> {
        let stages = match code {
            b"DD" => [true, false, false],
            b"AU" => [false, true, false],
            b"UA" => [false, false, true],
            b"UD" => [true, true, false],
            b"DU" => [true, false, true],
            b"AA" => [false, true, true],
            b"UU" => [true, true, true],
            _ => return None,
        };
        Some(Self { path, stages })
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

fn literal(top: &Path, args: &[&str], path: &Path) -> Result<(), repo::Failure> {
    let mut list = path.as_os_str().as_bytes().to_vec();
    list.push(0);
    let mut all = vec!["--literal-pathspecs"];
    all.extend(args);
    all.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    repo::update(top, &all, &list)
}
