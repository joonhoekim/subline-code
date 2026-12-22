//! The line of the Changes panel: the branch and how far it is from its
//! upstream. Cheap enough to read together with the changes, and local.
use super::operation::Kind;
use crate::changes::repo;
use std::{os::unix::ffi::OsStrExt, path::Path};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// None while HEAD is detached.
    pub branch: Option<String>,
    pub at: String,
    pub upstream: Option<String>,
    /// The remote branch was deleted.
    pub gone: bool,
    pub ahead: usize,
    pub behind: usize,
    pub busy: Option<Kind>,
}

pub fn read(root: &Path) -> Option<Status> {
    let dir = repo::read(root, &["rev-parse", "--absolute-git-dir"]).ok()?;
    let dir = Path::new(std::ffi::OsStr::from_bytes(dir.strip_suffix(b"\n")?)).to_owned();
    let has = |name: &str| dir.join(name).exists();
    let busy = if has("rebase-merge") || has("rebase-apply/rebasing") {
        Some(Kind::Rebase)
    } else if has("rebase-apply/applying") {
        Some(Kind::Apply)
    } else if has("MERGE_HEAD") {
        Some(Kind::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Kind::Pick)
    } else if has("REVERT_HEAD") {
        Some(Kind::Revert)
    } else {
        None
    };
    let mut status = Status {
        busy,
        ..Default::default()
    };
    let Some(full) = repo::line(root, &["symbolic-ref", "--quiet", "HEAD"]) else {
        status.at = repo::line(root, &["rev-parse", "--short", "HEAD"])?;
        return Some(status);
    };
    status.branch = Some(super::short(&full).into());
    let format = "--format=%(refname)%00%(upstream)%00%(upstream:track,nobracket)";
    let refs = repo::line(root, &["for-each-ref", format, &full]).unwrap_or_default();
    let mut fields = refs.lines().find_map(|line| {
        let mut fields = line.split('\0');
        (fields.next() == Some(&full)).then_some(fields)
    });
    let mut next = || fields.as_mut().and_then(Iterator::next).unwrap_or_default();
    let upstream = next();
    if !upstream.is_empty() {
        status.upstream = Some(super::short(upstream).into());
        let track = next();
        status.gone = track == "gone";
        for part in track.split(", ") {
            let count = |word| part.strip_prefix(word).and_then(|n: &str| n.parse().ok());
            status.ahead = count("ahead ").unwrap_or(status.ahead);
            status.behind = count("behind ").unwrap_or(status.behind);
        }
    }
    Some(status)
}

impl Status {
    /// The branch, and what to say at the end of the line.
    pub fn words(&self) -> (String, String) {
        let name = match &self.branch {
            Some(branch) => branch.clone(),
            None => format!("No branch, at {}", self.at),
        };
        let state = if let Some(kind) = self.busy {
            kind.doing().into()
        } else if self.branch.is_none() {
            String::new()
        } else if self.upstream.is_none() {
            "Not published".into()
        } else if self.gone {
            "Gone on remote".into()
        } else {
            let mut parts = vec![];
            if self.ahead > 0 {
                parts.push(format!("↑{}", self.ahead));
            }
            if self.behind > 0 {
                parts.push(format!("↓{}", self.behind));
            }
            if parts.is_empty() {
                parts.push("✓".into());
            }
            parts.join(" ")
        };
        (name, state)
    }
}
