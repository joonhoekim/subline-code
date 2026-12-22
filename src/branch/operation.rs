//! A merge, rebase, cherry-pick or revert that waits for the user.
use super::{Commit, config::Config, short};
use crate::changes::{base, repo};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Merge,
    Rebase,
    Pick,
    Revert,
    /// `git am`, which applies patches from mail.
    Apply,
}

impl Kind {
    pub fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::Pick => "cherry-pick",
            Self::Revert => "revert",
            Self::Apply => "am",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Apply => "patch series",
            _ => self.command(),
        }
    }

    pub fn doing(self) -> &'static str {
        match self {
            Self::Merge => "Merging",
            Self::Rebase => "Rebasing",
            Self::Pick => "Cherry-picking",
            Self::Revert => "Reverting",
            Self::Apply => "Applying patches",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub kind: Kind,
    /// The branch that is rebased. HEAD is detached meanwhile.
    pub branch: Option<String>,
    /// What comes in: the other branch, or the new base of a rebase.
    pub other: Option<String>,
    pub step: Option<(usize, usize)>,
    /// The commit it stopped at.
    pub at: Option<String>,
    /// Stopped after a commit so that the user can change it.
    pub editing: bool,
    /// Where an abort returns to.
    pub back: Option<String>,
    /// Commits made since then.
    pub made: usize,
    /// What a conflict calls "ours" and "theirs", by name. In a rebase ours
    /// is the new base, and theirs is the user's own commit.
    pub sides: [String; 2],
}

fn line(path: PathBuf) -> Option<String> {
    let mut text = vec![];
    File::open(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut text)
        .ok()?;
    let text = String::from_utf8_lossy(&text);
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// A branch at this commit, or its short hash. New branches often start at
/// the same one, so the branch that `message` names or that `own` follows or is
/// compared with comes before any other.
fn name(root: &Path, id: &str, own: Option<&str>, message: &str) -> String {
    let point = format!("--points-at={id}");
    let args = [
        "for-each-ref",
        &point,
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ];
    let refs = repo::line(root, &args).unwrap_or_default();
    let names = refs.lines().filter(|r| !r.ends_with("/HEAD"));
    let names: Vec<_> = names.filter(|n| Some(short(n)) != own).collect();
    let said: Vec<_> = message.split([' ', '\'']).collect();
    let mut found = names.iter().find(|n| said.contains(&short(n))).copied();
    if found.is_none() && names.len() > 1 {
        let up = own.and_then(|own| Config::read(root).ok()?.upstream(own)?.tracking);
        let base = base::find(
            root,
            &own.map_or("HEAD".into(), |o| format!("refs/heads/{o}")),
        );
        let near = [up, base.map(|b| b.full)];
        let mut near = near.iter().flatten();
        found = near.find_map(|full| names.iter().find(|n| **n == full).copied());
    }
    match found.or(names.first().copied()) {
        Some(name) => short(name).into(),
        None => id.chars().take(8).collect(),
    }
}

fn describe(root: &Path, rev: &str) -> Option<String> {
    repo::line(
        root,
        &[
            "show",
            "--no-patch",
            "--encoding=UTF-8",
            "--format=%h %s",
            rev,
        ],
    )
}

/// The folder with the state of a rebase. `git am` uses one of them too.
fn rebase(dir: &Path) -> Option<&'static str> {
    let mut all = ["rebase-merge", "rebase-apply"].into_iter();
    all.find(|d| dir.join(d).exists() && !dir.join(d).join("applying").exists())
}

/// What waits, from the files in the Git directory of the checkout.
pub fn kind(dir: &Path) -> Option<Kind> {
    let has = |name: &str| dir.join(name).exists();
    // A rebase uses the files of the others for its single steps.
    Some(if rebase(dir).is_some() {
        Kind::Rebase
    } else if has("rebase-apply") {
        Kind::Apply
    } else if has("MERGE_HEAD") {
        Kind::Merge
    } else if has("CHERRY_PICK_HEAD") {
        Kind::Pick
    } else if has("REVERT_HEAD") {
        Kind::Revert
    } else {
        // Between two commits of a longer pick only the plan is left.
        match line(dir.join("sequencer/todo"))?.split(' ').next()? {
            "revert" => Kind::Revert,
            _ => Kind::Pick,
        }
    })
}

/// `branch` is the checked out branch, None while HEAD is detached.
pub fn read(root: &Path, dir: &Path, branch: Option<&str>) -> Option<Operation> {
    let kind = kind(dir)?;
    let has = |name: &str| dir.join(name).exists();
    let get = |name: &str| line(dir.join(name));
    let number = |name: &str| get(name)?.parse().ok();
    let here = branch.unwrap_or("HEAD").to_owned();
    let at = |name| describe(root, name);
    let mut found = Operation {
        kind,
        branch: branch.map(Into::into),
        other: None,
        step: None,
        at: None,
        editing: false,
        back: get("sequencer/head"),
        made: 0,
        sides: [here, "the other side".into()],
    };
    match kind {
        Kind::Merge => {
            let message = get("MERGE_MSG").unwrap_or_default();
            let other = get("MERGE_HEAD").map(|id| name(root, &id, branch, &message));
            found.sides[1] = other.clone().unwrap_or_default();
            found.other = other;
        }
        Kind::Rebase => {
            let dir = rebase(dir)?;
            let file = |name: &str| format!("{dir}/{name}");
            let own = get(&file("head-name")).filter(|n| n.starts_with("refs/heads/"));
            let own = own.map(|n| short(&n).to_owned());
            let onto = get(&file("onto")).map(|id| name(root, &id, own.as_deref(), ""));
            let steps = if dir == "rebase-merge" {
                ("msgnum", "end")
            } else {
                ("next", "last")
            };
            found.step = number(&file(steps.0)).zip(number(&file(steps.1)));
            found.at = at("REBASE_HEAD");
            found.editing = has(&file("amend"));
            found.back = get(&file("orig-head"));
            let start = get(&file("onto")).map(|onto| format!("{onto}..HEAD"));
            found.made = start.map_or(0, |range| count(root, &range));
            found.sides = [
                onto.clone().unwrap_or_default(),
                own.clone().unwrap_or("the rebased commit".into()),
            ];
            found.branch = own;
            found.other = onto;
        }
        Kind::Pick | Kind::Revert => {
            let head = if kind == Kind::Pick {
                "CHERRY_PICK_HEAD"
            } else {
                "REVERT_HEAD"
            };
            found.at = at(head);
            if let Some(commit) = &found.at {
                found.sides[1] = if kind == Kind::Pick {
                    commit.clone()
                } else {
                    format!("before {commit}")
                };
            }
            let start = found.back.as_ref().map(|back| format!("{back}..HEAD"));
            found.made = start.map_or(0, |range| count(root, &range));
        }
        Kind::Apply => {
            found.step = number("rebase-apply/next").zip(number("rebase-apply/last"));
            // Git returns to where it started, unless somebody committed since.
            let head = repo::line(root, &["rev-parse", "HEAD"]);
            let safe = get("rebase-apply/abort-safety");
            let start = get("ORIG_HEAD").filter(|_| safe.is_none() || safe == head);
            found.back = start;
            found.sides[1] = "the patch".into();
            let start = found.back.as_ref().map(|back| format!("{back}..HEAD"));
            found.made = start.map_or(0, |range| count(root, &range));
        }
    }
    Some(found)
}

fn count(root: &Path, range: &str) -> usize {
    let count = repo::line(root, &["rev-list", "--count", range, "--"]);
    count.and_then(|c| c.parse().ok()).unwrap_or(0)
}

impl Operation {
    /// The files whose changes an abort or a skip throws away. Only a rebase
    /// resets those too that were never staged.
    pub fn loses<'a>(&self, shown: &'a super::Snapshot) -> Vec<&'a PathBuf> {
        let more = match self.kind {
            Kind::Rebase => &shown.changed,
            _ => &shown.staged,
        };
        let conflicts = shown.conflicts.iter().map(|c| &c.path);
        conflicts.chain(more).collect()
    }

    /// Whether it is still at the same place.
    pub fn same(&self, other: &Self) -> bool {
        (self.kind, self.step, &self.at, self.made)
            == (other.kind, other.step, &other.at, other.made)
    }

    pub fn title(&self) -> String {
        let doing = self.kind.doing();
        let mut text = match (self.kind, &self.branch, &self.other) {
            (Kind::Merge, Some(own), Some(other)) => format!("{doing} {other} into {own}"),
            (Kind::Merge, None, Some(other)) => format!("{doing} {other}"),
            (Kind::Rebase, Some(own), Some(other)) => format!("{doing} {own} onto {other}"),
            (Kind::Rebase, None, Some(other)) => format!("{doing} onto {other}"),
            (_, Some(own), _) => format!("{doing} on {own}"),
            _ => doing.into(),
        };
        if let Some((n, of)) = self.step {
            text += &format!(" · {n} of {of}");
        }
        text
    }
}

/// The merge commits of a list, which a rebase leaves out.
pub fn merges(commits: &[Commit]) -> usize {
    commits.iter().filter(|c| c.merge).count()
}
