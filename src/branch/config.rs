//! What Git's configuration says about remotes and where a push goes.
use super::{Destination, Target};
use crate::changes::repo;
use std::{collections::HashMap, path::Path};

/// Every value, read once. Sections and names are in lower case, as Git
/// prints them.
#[derive(Debug, Default)]
pub struct Config {
    values: HashMap<String, Vec<String>>,
    /// The names of the remotes, origin first.
    pub remotes: Vec<String>,
}

impl Config {
    pub fn read(root: &Path) -> Result<Self, String> {
        Ok(Self::parse(&repo::read(root, &["config", "--list", "-z"])?))
    }

    fn parse(bytes: &[u8]) -> Self {
        let mut all = HashMap::<String, Vec<String>>::new();
        for entry in bytes.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let text = String::from_utf8_lossy(entry);
            let (key, value) = text.split_once('\n').unwrap_or((&text, "true"));
            all.entry(key.into()).or_default().push(value.into());
        }
        let names = all.keys().filter_map(|key| {
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some(name.to_owned())
        });
        let mut remotes: Vec<_> = names.collect();
        remotes.sort_by_key(|n| (n != "origin", n.clone()));
        Self {
            values: all,
            remotes,
        }
    }

    /// The last value counts.
    pub fn get(&self, key: &str) -> Option<&str> {
        let value = self.values.get(key)?.last()?;
        Some(value.as_str()).filter(|v| !v.is_empty())
    }

    pub fn branch(&self, branch: &str, name: &str) -> Option<&str> {
        self.get(&format!("branch.{branch}.{name}"))
    }

    fn refspecs(&self, remote: &str) -> impl Iterator<Item = (&str, &str)> {
        let specs = self.values.get(&format!("remote.{remote}.fetch"));
        let specs = specs.into_iter().flatten();
        specs.filter_map(|s| s.strip_prefix('+').unwrap_or(s).split_once(':'))
    }

    /// Where a fetch puts a branch of a remote.
    pub fn tracking(&self, remote: &str, name: &str) -> Option<String> {
        let full = format!("refs/heads/{name}");
        self.refspecs(remote)
            .find_map(|(from, to)| mapped(from, to, &full))
    }

    /// The remote and branch that a local copy stands for.
    pub fn source(&self, tracking: &str) -> Option<(String, String)> {
        self.remotes.iter().find_map(|remote| {
            let mut specs = self.refspecs(remote);
            let full = specs.find_map(|(from, to)| mapped(to, from, tracking))?;
            let name = full.strip_prefix("refs/heads/")?.to_owned();
            Some((remote.clone(), name))
        })
    }

    fn target(&self, remote: &str, name: &str) -> Target {
        Target {
            remote: remote.into(),
            name: name.into(),
            tracking: self.tracking(remote, name),
            tip: None,
        }
    }

    /// The branch that a pull reads. A remote of "." is this repository.
    pub fn upstream(&self, branch: &str) -> Option<Target> {
        let remote = self.branch(branch, "remote")?;
        let merge = self.branch(branch, "merge")?;
        if remote == "." {
            return Some(Target {
                remote: ".".into(),
                name: super::short(merge).into(),
                tracking: Some(merge.into()),
                tip: None,
            });
        }
        Some(self.target(remote, merge.strip_prefix("refs/heads/")?))
    }

    /// Where `git push` would send a branch. Where Git itself refuses to
    /// choose, the user does. `mapped` is the answer of a push refspec.
    pub fn destination(&self, branch: &str, mapped: Option<&str>) -> Destination {
        let own = self.branch(branch, "remote").filter(|r| *r != ".");
        let explicit = self
            .branch(branch, "pushremote")
            .or(self.get("remote.pushdefault"));
        let upstream = self.upstream(branch).filter(|u| u.remote != ".");
        let Some(remote) = explicit.or(own) else {
            return match &self.remotes[..] {
                [] => Destination::None("This repository has no remote"),
                [one] if self.get("push.default") != Some("nothing") => {
                    Destination::To(self.target(one, branch))
                }
                all => Destination::Choose(all.iter().map(|r| self.target(r, branch)).collect()),
            };
        };
        if let Some(name) = mapped.and_then(|m| m.strip_prefix("refs/heads/")) {
            return Destination::To(self.target(remote, name));
        }
        let same = self.target(remote, branch);
        // Only an upstream on the remote that is pushed to says anything.
        let upstream = upstream.filter(|u| u.remote == remote);
        match (self.get("push.default").unwrap_or("simple"), upstream) {
            ("upstream" | "tracking", Some(up)) => Destination::To(up),
            ("current" | "matching", _) => Destination::To(same),
            ("nothing", up) => {
                let up = up.filter(|u| u.name != branch);
                Destination::Choose([same].into_iter().chain(up).collect())
            }
            // The upstream has another name, often the branch this one was
            // started from.
            (_, Some(up)) if up.name != branch => Destination::Choose(vec![same, up]),
            _ => Destination::To(same),
        }
    }

    /// The branches of a remote that others build on.
    pub fn is_base(&self, target: &Target, default: Option<&str>, base: Option<&str>) -> bool {
        let tracking = target.tracking.as_deref();
        ["main", "master"].contains(&target.name.as_str())
            || tracking.is_some() && (tracking == default || tracking == base)
            || base == Some(&format!("refs/heads/{}", target.name))
    }
}

/// One side of a refspec for the other, with at most one star on each.
fn mapped(from: &str, to: &str, name: &str) -> Option<String> {
    let Some((start, end)) = from.split_once('*') else {
        return (from == name).then(|| to.to_owned());
    };
    let middle = name.strip_prefix(start)?.strip_suffix(end)?;
    Some(to.replacen('*', middle, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(lines: &[&str]) -> Config {
        let text: String = lines
            .iter()
            .map(|l| l.replacen('=', "\n", 1) + "\0")
            .collect();
        Config::parse(text.as_bytes())
    }

    const ORIGIN: [&str; 2] = [
        "remote.origin.url=a",
        "remote.origin.fetch=+refs/heads/*:refs/remotes/origin/*",
    ];
    const FORK: [&str; 2] = [
        "remote.fork.url=b",
        "remote.fork.fetch=+refs/heads/*:refs/remotes/fork/*",
    ];

    fn goes(lines: &[&[&str]]) -> Vec<String> {
        match config(&lines.concat()).destination("topic", None) {
            Destination::None(_) => vec![],
            Destination::To(t) => vec![t.label()],
            Destination::Choose(all) => {
                let all = all.iter().map(|t| format!("? {}", t.label()));
                all.collect()
            }
        }
    }

    #[test]
    fn a_push_goes_where_git_would_send_it_and_asks_where_git_refuses() {
        let up = |name: &str| {
            vec![
                "branch.topic.remote=origin".to_owned(),
                format!("branch.topic.merge=refs/heads/{name}"),
            ]
        };
        let (same, main) = (up("topic"), up("main"));
        let same: Vec<_> = same.iter().map(String::as_str).collect();
        let main: Vec<_> = main.iter().map(String::as_str).collect();
        assert!(goes(&[]).is_empty());
        assert_eq!(goes(&[&ORIGIN]), ["origin/topic"]);
        assert_eq!(goes(&[&ORIGIN, &FORK]), ["? origin/topic", "? fork/topic"]);
        assert_eq!(goes(&[&ORIGIN, &FORK, &same]), ["origin/topic"]);
        // Started from origin/main with its upstream: never push there unasked.
        assert_eq!(goes(&[&ORIGIN, &main]), ["? origin/topic", "? origin/main"]);
        let how = |value| goes(&[&ORIGIN, &main, &[value]]);
        assert_eq!(how("push.default=upstream"), ["origin/main"]);
        assert_eq!(how("push.default=current"), ["origin/topic"]);
        assert_eq!(
            how("push.default=nothing"),
            ["? origin/topic", "? origin/main"]
        );
        // A fork: pull from origin/main, push to fork/topic.
        for setting in ["remote.pushdefault=fork", "branch.topic.pushremote=fork"] {
            assert_eq!(goes(&[&ORIGIN, &FORK, &main, &[setting]]), ["fork/topic"]);
        }
    }

    #[test]
    fn a_remote_branch_and_its_local_copy_name_each_other() {
        let c = config(&[
            "remote.up.url=a",
            "remote.up.fetch=+refs/heads/*:refs/remotes/other/*",
        ]);
        let copy = c.tracking("up", "a/b").unwrap();
        assert_eq!(copy, "refs/remotes/other/a/b");
        assert_eq!(c.source(&copy), Some(("up".into(), "a/b".into())));
        assert_eq!(c.source("refs/heads/a"), None);
    }

    #[test]
    fn a_local_branch_can_be_the_upstream_but_is_no_place_to_push() {
        let local = [
            "branch.topic.remote=.",
            "branch.topic.merge=refs/heads/main",
        ];
        let up = config(&local).upstream("topic").unwrap();
        assert_eq!(up.tracking.as_deref(), Some("refs/heads/main"));
        assert_eq!(goes(&[&ORIGIN, &local]), ["origin/topic"]);
    }
}
