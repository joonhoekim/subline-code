//! The branch that the work of a branch is compared with. The user's choice
//! is kept in the repository's configuration, where Git moves and deletes it
//! together with the branch, and every worktree finds it.
use super::output;
use std::path::Path;

const DEFAULTS: [&str; 5] = [
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Base {
    /// Such as refs/remotes/origin/main.
    pub full: String,
    pub tip: String,
    pub chosen: bool,
}

/// The name of the configuration entry for a branch.
pub fn key(branch: &str) -> String {
    format!("branch.{branch}.slcBase")
}

/// A reference as a person writes it.
pub fn short(full: &str) -> &str {
    ["refs/heads/", "refs/remotes/", "refs/"]
        .iter()
        .find_map(|p| full.strip_prefix(p))
        .unwrap_or(full)
}

fn text(root: &Path, args: &[&str]) -> Option<String> {
    let text = String::from_utf8(output(root, args).ok()?).ok()?;
    Some(text.trim_end().to_owned()).filter(|t| !t.is_empty())
}

/// The user's choice for a branch, which may no longer exist.
pub fn chosen(root: &Path, branch: &str) -> Option<String> {
    text(root, &["config", "--get", &key(branch)])
}

/// `current` is the full name of the checked out branch, or HEAD.
pub fn find(root: &Path, current: &str) -> Option<Base> {
    let own = current.strip_prefix("refs/heads/");
    let chosen = own.and_then(|b| chosen(root, b)).filter(|c| c != current);
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
    ];
    args.extend(DEFAULTS);
    args.extend(chosen.as_deref());
    let refs = String::from_utf8_lossy(&output(root, &args).ok()?).into_owned();
    let look = |name: &str| {
        let (tip, target) = refs
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.split_once(' '))?;
        let full = if target.is_empty() { name } else { target };
        Some((full.to_owned(), tip.to_owned()))
    };
    if let Some((full, tip)) = chosen.as_deref().and_then(look) {
        return Some(Base {
            full,
            tip,
            chosen: true,
        });
    }
    let default = DEFAULTS.into_iter().find_map(look);
    let (full, tip) = match default {
        Some(found) if found.0 != current => found,
        _ => {
            let args = [
                "rev-parse",
                "@{upstream}",
                "--symbolic-full-name",
                "@{upstream}",
            ];
            let upstream = text(root, &args)?;
            let (tip, full) = upstream.split_once('\n')?;
            (full.to_owned(), tip.to_owned())
        }
    };
    Some(Base {
        full,
        tip,
        chosen: false,
    })
}

/// A new branch that starts at another one is compared with that one, unless
/// it is the default anyway. Without a note the default counts, so a failure
/// only costs a click.
pub fn remember(root: &Path, branch: &str, start: &str) {
    let args = ["rev-parse", "--symbolic-full-name", start];
    let Some(full) = text(root, &args).filter(|f| f.starts_with("refs/")) else {
        return;
    };
    let name = |full: &str| {
        full.strip_prefix("refs/remotes/origin/")
            .unwrap_or(short(full))
            .to_owned()
    };
    let default = DEFAULTS.into_iter().find_map(|name| {
        let args = ["rev-parse", "--verify", "--quiet", "--symbolic-full-name"];
        text(root, &[&args[..], &[name]].concat())
    });
    if default.is_none_or(|d| name(&d) != name(&full)) && full != format!("refs/heads/{branch}") {
        let _ = output(root, &["config", &key(branch), &full]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;

    #[test]
    fn a_branch_that_starts_from_another_one_is_compared_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["commit", "-q", "--allow-empty", "-m", "one"]);
        for (branch, start, base) in [
            ("first", "main", "refs/heads/main"),
            ("second", "first", "refs/heads/first"),
        ] {
            git(root, &["switch", "-q", "-c", branch, start]);
            remember(root, branch, start);
            // The default needs no note, so a later default counts.
            let noted = chosen(root, branch).is_some();
            assert_eq!(noted, start != "main");
            let found = find(root, &format!("refs/heads/{branch}")).unwrap();
            assert_eq!((found.full.as_str(), found.chosen), (base, noted));
        }
        git(root, &["branch", "-q", "-D", "first"]);
        let found = find(root, "refs/heads/second").unwrap();
        assert_eq!(
            (found.full.as_str(), found.chosen),
            ("refs/heads/main", false)
        );
    }
}
