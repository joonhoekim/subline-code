//! Read where a branch stands, from local references only.
use super::{
    Commit, Destination, Fate, Range, Target,
    config::Config,
    conflict::{self, Conflict},
    operation::{self, Operation},
    short,
};
use crate::changes::{base, repo};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Commits listed by name. More are only counted.
pub const LISTED: usize = 300;
/// Entries of the reflog that tell which commits were here before.
const REMEMBERED: &str = "--max-count=2000";

#[derive(Clone, Debug, PartialEq)]
pub struct Base {
    /// Such as refs/remotes/origin/main.
    pub full: String,
    pub tip: String,
    /// The user chose it for this branch.
    pub chosen: bool,
    pub remote: Option<String>,
    /// Commits of this branch that it lacks, and the other way round.
    pub ours: Range,
    pub new: Range,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub head: Option<String>,
    /// None while HEAD is detached.
    pub branch: Option<String>,
    pub remotes: Vec<String>,
    pub upstream: Option<Target>,
    /// Commits of this branch that the upstream lacks.
    pub ahead: usize,
    pub incoming: Range,
    pub destination: Destination,
    /// Commits a push would add there.
    pub outgoing: Range,
    /// Commits only the destination has. A force push removes them.
    pub lost: Range,
    /// The destination is a branch that others build on.
    pub shared: bool,
    pub base: Option<Base>,
    /// The base the user chose is not there any more.
    pub missing: Option<String>,
    pub operation: Option<Operation>,
    pub sides: [String; 2],
    pub conflicts: Vec<Conflict>,
    /// Changed files that Git tracks, without the conflicts.
    pub changed: Vec<PathBuf>,
    /// Those of them that differ from HEAD in the index.
    pub staged: Vec<PathBuf>,
    /// Commits of a detached HEAD that no branch or tag has.
    pub loose: Range,
    pub fetched: Option<SystemTime>,
}

impl Snapshot {
    /// The one place a push goes to.
    pub fn target(&self) -> Option<&Target> {
        match &self.destination {
            Destination::To(target) => Some(target),
            _ => None,
        }
    }

    /// The remotes this branch has to do with.
    pub fn fetches(&self) -> Vec<String> {
        let own = self.upstream.iter().chain(self.target());
        let own = own.map(|t| &t.remote);
        let base = self.base.iter().filter_map(|b| b.remote.as_ref());
        let mut found: Vec<String> = vec![];
        for remote in own.chain(base) {
            // A branch can also follow an address without a name.
            if self.remotes.contains(remote) && !found.contains(remote) {
                found.push(remote.clone());
            }
        }
        if found.is_empty() {
            found.clone_from(&self.remotes);
        }
        found
    }

    /// Both sides have commits that the other lacks.
    pub fn apart(&self) -> bool {
        self.ahead > 0 && self.incoming.count > 0
    }

    pub fn known_upstream(&self) -> Option<&Target> {
        self.upstream.as_ref().filter(|u| u.tip.is_some())
    }

    /// The remote branch only lacks a rewrite: all that it has on its own was
    /// here before, or is still here as another commit.
    pub fn rewritten(&self) -> bool {
        let lost = &self.lost;
        self.outgoing.count > 0 && lost.count > 0 && lost.others() == 0
    }

    /// Whether the push destination and the upstream are one branch.
    pub fn central(&self) -> bool {
        let (up, to) = (self.upstream.as_ref(), self.target());
        up.zip(to)
            .is_some_and(|(up, to)| up.remote == to.remote && up.name == to.name)
    }
}

struct Files {
    head: Option<String>,
    branch: Option<String>,
    changed: Vec<PathBuf>,
    staged: Vec<PathBuf>,
    conflicts: Vec<Conflict>,
}

fn files(root: &Path) -> Result<Files, String> {
    let args = [
        "status",
        "--porcelain=v2",
        "--branch",
        "-z",
        "--untracked-files=no",
        "--no-renames",
        // Edits inside a submodule are in nobody's way here.
        "--ignore-submodules=dirty",
    ];
    let bytes = repo::read(root, &args)?;
    let mut files = Files {
        head: None,
        branch: None,
        changed: vec![],
        staged: vec![],
        conflicts: vec![],
    };
    for record in bytes.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        if let Some(id) = record.strip_prefix(b"# branch.oid ") {
            let id = String::from_utf8_lossy(id);
            files.head = (id != "(initial)").then(|| id.into_owned());
        } else if let Some(name) = record.strip_prefix(b"# branch.head ") {
            // Another spelling of the name would push to another branch.
            let name = str::from_utf8(name)
                .map_err(|_| "The name of this branch is not UTF-8. Use a shell for it")?;
            files.branch = (name != "(detached)").then(|| name.to_owned());
        } else if matches!(record[0], b'1' | b'u') {
            let count = if record[0] == b'1' { 9 } else { 11 };
            let fields: Vec<_> = record.splitn(count, |&b| b == b' ').collect();
            let path = fields.last().filter(|_| fields.len() == count);
            let path = OsStr::from_bytes(path.ok_or("Invalid git status record")?);
            match Conflict::parse(&fields, path.into()) {
                Some(conflict) => files.conflicts.push(conflict),
                None => {
                    if fields[1].first() != Some(&b'.') {
                        files.staged.push(path.into());
                    }
                    files.changed.push(path.into());
                }
            }
        }
    }
    Ok(files)
}

/// The commits of `to` that `from` lacks. The same two commits always have
/// the same answer, so an earlier one is used again.
fn range(root: &Path, from: &str, to: &str, old: &[&Range]) -> Result<Range, String> {
    let mut found = Range {
        from: from.into(),
        to: to.into(),
        ..Default::default()
    };
    if from == to {
        return Ok(found);
    }
    let known = |r: &&&Range| r.from == from && r.to == to && !from.starts_with("--");
    if let Some(known) = old.iter().find(known) {
        return Ok((*known).clone());
    }
    let count = repo::line(root, &["rev-list", "--count", to, "--not", from, "--"]);
    let count = count.ok_or("Cannot compare the branches")?;
    found.count = count.parse().map_err(|_| "Invalid git count")?;
    if found.count > 0 {
        let most = format!("--max-count={LISTED}");
        let args = [
            "log",
            "-z",
            "--encoding=UTF-8",
            "--no-show-signature",
            "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%s",
            &most,
            to,
            "--not",
            from,
            "--",
        ];
        let text = repo::read(root, &args)?;
        let text = String::from_utf8_lossy(&text);
        for entry in text.split('\0').filter(|e| !e.is_empty()) {
            let mut fields = entry.splitn(6, '\x1f').map(str::to_owned);
            let mut next = || fields.next().unwrap_or_default();
            found.commits.push(Commit {
                id: next(),
                short: next(),
                merge: next().contains(' '),
                author: next(),
                email: next(),
                subject: next(),
                fate: Fate::Unknown,
                own: false,
            });
        }
    }
    Ok(found)
}

/// Tell apart what a force push replaces and what it takes from others.
fn judge(root: &Path, lost: &mut Range, head: &str, branch: &str) {
    let tip = lost.to.clone();
    let both = format!("{head}...{tip}");
    let args = [
        "rev-list",
        "--cherry-mark",
        "--right-only",
        "--max-count=2000",
        &both,
        "--",
    ];
    let marks = repo::line(root, &args).unwrap_or_default();
    let same: HashSet<_> = marks.lines().filter_map(|l| l.strip_prefix('=')).collect();
    let log = format!("refs/heads/{branch}");
    let args = ["log", "-g", REMEMBERED, "--format=%H", &log, "--"];
    let before = repo::line(root, &args).unwrap_or_default();
    let mut list = format!("{tip}\n^{head}\n");
    before.lines().for_each(|id| list += &format!("^{id}\n"));
    let args = ["rev-list", "--ignore-missing", "--stdin"];
    let foreign = repo::read_with(root, &args, Some(list.as_bytes()));
    let foreign = foreign.map(|out| String::from_utf8_lossy(&out).into_owned());
    let foreign: Option<HashSet<_>> = foreign.as_ref().ok().map(|f| f.lines().collect());
    // Such as "Name <name@example.org> 1700000000 +0000".
    let me = repo::line(root, &["var", "GIT_AUTHOR_IDENT"]).unwrap_or_default();
    let me = me.rsplit_once('<').and_then(|(_, r)| r.split_once('>'));
    for commit in &mut lost.commits {
        commit.own = me.is_some_and(|(email, _)| email.eq_ignore_ascii_case(&commit.email));
        let id = commit.id.as_str();
        commit.fate = if same.contains(id) {
            Fate::Same
        } else if foreign.as_ref().is_some_and(|f| !f.contains(id)) {
            Fate::Earlier
        } else {
            Fate::Foreign
        };
    }
}

fn last_fetch(root: &Path, dir: &Path) -> Option<SystemTime> {
    // A fetch from a shell leaves this file, and an empty one when it failed.
    let shell = dir.join("FETCH_HEAD").metadata().ok();
    let shell = shell
        .filter(|m| m.len() > 0)
        .and_then(|m| m.modified().ok());
    shell.max(super::fetch::last(root))
}

pub fn inspect(root: &Path, old: Option<&Snapshot>) -> Result<Snapshot, String> {
    let files = files(root)?;
    let config = Config::read(root)?;
    let dir = repo::read(root, &["rev-parse", "--absolute-git-dir"])?;
    let dir = PathBuf::from(OsStr::from_bytes(dir.strip_suffix(b"\n").unwrap_or(&dir)));
    let operation = operation::read(root, &dir, files.branch.as_deref());
    let branch = files.branch.as_deref();
    let full = branch.map(|b| format!("refs/heads/{b}"));

    let mut upstream = branch.and_then(|b| config.upstream(b));
    let mut destination = match (branch, &full) {
        (Some(branch), Some(full)) => {
            let args = ["for-each-ref", "--format=%(push:remoteref)", full];
            config.destination(branch, repo::line(root, &args).as_deref())
        }
        _ => Destination::None("No branch is checked out"),
    };

    let own = full.as_deref().unwrap_or("HEAD");
    let base = files.head.as_ref().and_then(|_| base::find(root, own));
    let missing = branch
        .and_then(|b| config.branch(b, "slcbase"))
        .filter(|c| !base.as_ref().is_some_and(|b| b.full == *c))
        .filter(|c| Some(*c) != full.as_deref())
        .map(Into::into);

    // The commits of all remote branches in question at once.
    let targets: Vec<&mut Target> = match &mut destination {
        Destination::None(_) => vec![],
        Destination::Choose(all) => all.iter_mut().collect(),
        Destination::To(target) => vec![target],
    };
    let targets: Vec<_> = targets.into_iter().chain(&mut upstream).collect();
    let wanted: Vec<_> = targets.iter().filter_map(|t| t.tracking.clone()).collect();
    let mut tips = HashMap::new();
    let mut default = None;
    if !wanted.is_empty() {
        let format = "--format=%(refname) %(objectname) %(symref)";
        let remotes: Vec<_> = targets.iter().map(|t| &t.remote).collect();
        let heads: Vec<_> = remotes
            .iter()
            .map(|r| format!("refs/remotes/{r}/HEAD"))
            .collect();
        let mut args = vec!["for-each-ref", format];
        args.extend(wanted.iter().chain(&heads).map(String::as_str));
        let refs = repo::read(root, &args)?;
        for line in String::from_utf8_lossy(&refs).lines() {
            let mut fields = line.split(' ');
            let (Some(name), Some(tip)) = (fields.next(), fields.next()) else {
                continue;
            };
            tips.insert(name.to_owned(), tip.to_owned());
            if Some(name) == heads.first().map(String::as_str) {
                default = fields.next().map(str::to_owned);
            }
        }
    }
    for target in targets {
        target.tip = target.tracking.as_ref().and_then(|t| tips.get(t)).cloned();
    }

    let known: Vec<&Range> = old.map_or(vec![], |old| {
        let base = old.base.iter().flat_map(|b| [&b.ours, &b.new]);
        [&old.lost, &old.incoming, &old.outgoing]
            .into_iter()
            .chain(base)
            .collect()
    });
    let mut found = Snapshot {
        branch: files.branch.clone(),
        remotes: config.remotes.clone(),
        ahead: 0,
        incoming: Range::default(),
        outgoing: Range::default(),
        lost: Range::default(),
        shared: false,
        base: None,
        missing,
        sides: conflict::sides(operation.as_ref(), branch),
        operation,
        conflicts: files.conflicts,
        changed: files.changed,
        staged: files.staged,
        loose: Range::default(),
        fetched: last_fetch(root, &dir),
        upstream,
        destination,
        head: files.head,
    };
    let Some(head) = found.head.clone() else {
        return Ok(found);
    };
    if found.branch.is_none() && found.operation.is_none() {
        // Not --all, which has HEAD as well.
        found.loose = range(root, "--glob=refs/*", &head, &known)?;
    }
    if let Some(tip) = found.upstream.as_ref().and_then(|u| u.tip.as_deref()) {
        found.incoming = range(root, &head, tip, &known)?;
        found.ahead = range(root, tip, &head, &known)?.count;
    }
    let to = found.target().cloned();
    match &to {
        Some(Target { tip: Some(tip), .. }) => {
            found.outgoing = range(root, tip, &head, &known)?;
            found.lost = range(root, &head, tip, &known)?;
            let judged = found.lost.commits.iter().all(|c| c.fate != Fate::Unknown);
            if found.outgoing.count > 0
                && !judged
                && let Some(branch) = &found.branch
            {
                judge(root, &mut found.lost, &head, branch);
            }
        }
        // A new branch brings what no remote has yet.
        _ => found.outgoing = range(root, "--remotes", &head, &known)?,
    }
    let base_name = base.as_ref().map(|b| b.full.as_str());
    let shared = |to: &Target| config.is_base(to, default.as_deref(), base_name);
    found.shared = to.as_ref().is_some_and(shared);
    if let Some(base) = base {
        found.base = Some(Base {
            remote: config.source(&base.full).map(|(remote, _)| remote),
            ours: range(root, &base.tip, &head, &known)?,
            new: range(root, &head, &base.tip, &known)?,
            full: base.full,
            tip: base.tip,
            chosen: base.chosen,
        });
    }
    Ok(found)
}

impl Base {
    pub fn name(&self) -> &str {
        short(&self.full)
    }
}
