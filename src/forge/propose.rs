//! What a new pull request for a branch would say: where it goes, its title
//! and its text. Reads only. Pushing belongs to the branch tab.
use crate::{
    branch::{Destination, inspect},
    changes::load,
    sessions::clean,
};
use std::path::Path;
use subline_forge::{Client, Local, Programs, local, remote};

pub struct Proposal {
    pub client: Client,
    /// The repository and the name of the branch there.
    pub source: String,
    pub branch: String,
    pub base: String,
    pub title: String,
    pub body: String,
    /// What the user should know before it is created.
    pub notes: Vec<String>,
}

pub enum Hurdle {
    /// The branch tab can help.
    Push(String),
    Other(String),
}

const TEMPLATE: u64 = 64 * 1024;
/// Commits to read for the title and the text.
const COMMITS: &str = "--max-count=50";

pub fn propose(root: &Path, base: Option<&str>, programs: &Programs) -> Result<Proposal, Hurdle> {
    let other = |e: String| Hurdle::Other(e);
    let snapshot = inspect::inspect(root, None).map_err(other)?;
    let Some(name) = snapshot.branch.clone() else {
        return Err(Hurdle::Other("Check out a branch first".into()));
    };
    let target = match &snapshot.destination {
        Destination::To(target) => target,
        Destination::Choose(_) => {
            return Err(Hurdle::Push(format!(
                "{name} is not pushed, and there are several remotes it can go to"
            )));
        }
        Destination::None(reason) => return Err(Hurdle::Other((*reason).into())),
    };
    if target.tip.is_none() {
        return Err(Hurdle::Push(format!("{name} is not pushed yet")));
    }
    let local = Local::read(root).map_err(|e| Hurdle::Other(e.message()))?;
    let named = local.remotes.iter().find(|r| r.name == target.remote);
    let source = match named {
        Some(remote) => remote.address.clone(),
        None => remote::Address::parse(&target.remote),
    };
    let source = source.ok_or_else(|| Hurdle::Other("No service hosts this branch".into()))?;
    let client = Client::open(root, programs)
        .and_then(Client::settle)
        .map_err(|e| Hurdle::Other(e.message()))?;
    let base = match base {
        Some(base) => base.to_owned(),
        None => client
            .default_branch()
            .map_err(|e| Hurdle::Other(e.message()))?,
    };
    let own = source.path.eq_ignore_ascii_case(&client.repo.path);
    if own && target.name == base {
        return Err(Hurdle::Other(format!(
            "{base} is the branch it would be merged into. Switch to another one first"
        )));
    }
    let mut notes = vec![];
    match snapshot.outgoing.count {
        0 => {}
        1 => notes.push("1 commit is not pushed and will be missing".into()),
        n => notes.push(format!("{n} commits are not pushed and will be missing")),
    }
    if !snapshot.changed.is_empty() {
        notes.push("Uncommitted changes will be missing".into());
    }
    let near = local.remote_of(&client.repo.host, &client.repo.path);
    let since = near.map(|r| format!("refs/remotes/{}/{base}", r.name));
    let commits = since.map(|since| commits(root, &since)).unwrap_or_default();
    let (title, mut body) = match &commits[..] {
        [(subject, body)] => (subject.clone(), body.clone()),
        [] => (name.clone(), String::new()),
        // In the order they were made.
        many => {
            let list = many.iter().rev().map(|(s, _)| format!("- {s}\n"));
            (words(&name), list.collect())
        }
    };
    if let Some(template) = template(root) {
        body = if body.is_empty() {
            template
        } else {
            format!("{}\n\n{template}", body.trim_end())
        };
    }
    Ok(Proposal {
        client,
        source: source.path,
        branch: target.name.clone(),
        base,
        title,
        body: body.trim_end().to_owned(),
        notes,
    })
}

/// `fix/tab-order` as `Tab order`.
fn words(branch: &str) -> String {
    let name = branch.rsplit('/').next().unwrap_or(branch);
    let name = name.replace(['-', '_'], " ");
    let mut letters = name.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// Subject and text of what the branch adds, the newest first.
fn commits(root: &Path, since: &str) -> Vec<(String, String)> {
    let range = format!("{since}..HEAD");
    let args = [
        "log",
        "--no-merges",
        "--no-show-signature",
        COMMITS,
        "--format=%s%x1f%b%x1e",
        &range,
        "--",
    ];
    let log = local::read(root, &args).unwrap_or_default();
    let entries = log.split('\u{1e}').filter_map(|e| e.split_once('\u{1f}'));
    entries
        .map(|(subject, body)| {
            let body = subline_forge::text::block(body);
            (clean(subject.trim()), body.trim().to_owned())
        })
        .collect()
}

/// The text the repository wants every pull request to start from.
fn template(root: &Path) -> Option<String> {
    let folders = ["", ".github", "docs", ".gitlab/merge_request_templates"];
    let names = ["pull_request_template.md", "default.md"];
    for (i, folder) in folders.iter().enumerate() {
        let name = names[usize::from(i == 3)];
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else {
            continue;
        };
        let mut found = entries.flatten().map(|e| e.file_name());
        let Some(file) = found.find(|f| f.to_string_lossy().eq_ignore_ascii_case(name)) else {
            continue;
        };
        let path = Path::new(folder).join(file);
        load::inside(root, &path).ok()?;
        let (bytes, _) = load::content(&root.join(&path), TEMPLATE).ok()?;
        let text = subline_forge::text::block(&String::from_utf8_lossy(&bytes));
        return Some(text.trim().to_owned()).filter(|t| !t.is_empty());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;
    use std::fs;

    #[test]
    fn a_branch_name_becomes_a_title_and_one_commit_speaks_for_itself() {
        assert_eq!(words("fix/tab-order"), "Tab order");
        assert_eq!(words("한글_이름"), "한글 이름");
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q", "-b", "main"]);
        let commit = |text: &str| {
            let args = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", text];
            git(root, &args);
        };
        commit("start");
        git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        commit("One\n\nWhy it is so.\n\nMore.");
        let since = "refs/remotes/origin/main";
        assert_eq!(
            commits(root, since),
            [("One".into(), "Why it is so.\n\nMore.".into())]
        );
        commit("Two");
        assert_eq!(commits(root, since)[0].0, "Two");
        assert_eq!(template(root), None);
        fs::create_dir(root.join(".github")).unwrap();
        fs::write(root.join(".github/PULL_REQUEST_TEMPLATE.md"), "## Why\n").unwrap();
        assert_eq!(template(root).as_deref(), Some("## Why"));
        // A link could lead anywhere.
        let secret = temp.path().join("secret");
        fs::write(&secret, "x").unwrap();
        fs::remove_file(root.join(".github/PULL_REQUEST_TEMPLATE.md")).unwrap();
        fs::remove_dir(root.join(".github")).unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("pull_request_template.md"), "x").unwrap();
        std::os::unix::fs::symlink(other.path(), root.join(".github")).unwrap();
        assert_eq!(template(root), None);
    }

    #[test]
    fn a_branch_that_is_not_pushed_goes_to_the_branch_tab_first() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q", "-b", "topic"]);
        git(
            root,
            &["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "a"],
        );
        git(
            root,
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        let Err(hurdle) = propose(root, None, &Programs::default()) else {
            panic!("nothing is pushed");
        };
        assert!(matches!(&hurdle, Hurdle::Push(t) if t.contains("not pushed")));
        git(root, &["checkout", "-q", "--detach"]);
        let Err(hurdle) = propose(root, None, &Programs::default()) else {
            panic!("there is no branch");
        };
        assert!(matches!(&hurdle, Hurdle::Other(t) if t == "Check out a branch first"));
    }
}
