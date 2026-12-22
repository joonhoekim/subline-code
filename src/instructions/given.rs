//! What a draft is written from: the changes, without files that Git ignores
//! or that look like secrets, and only as much as an agent needs.
use super::facts::unnamed;
use crate::changes::repo;
use std::{collections::HashSet, ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, time::Duration};
use subline_forge::run::{Failure, Limits, run};

/// Lines of one file and of all files. A longer one is only named.
const FILE: u64 = 1500;
const ALL: u64 = 5000;
/// Files whose lines are shown, and those that are named.
const FILES: usize = 100;
const NAMES: usize = 300;
/// In bytes: one file and all.
const PART: usize = 24 * 1024;
const TOTAL: usize = 120 * 1024;

#[derive(Debug, Default, PartialEq)]
pub struct Given {
    pub text: String,
    /// The names of the files kept back.
    pub kept_back: Vec<String>,
    /// How many others are there with only a part of their changes, or with
    /// nothing but their name: binary files and long changes.
    pub partly: usize,
}

/// What a draft is about: the commit, the branch and, for a commit message,
/// what is staged. A draft for another state describes something else.
pub fn state(root: &Path, staged: bool) -> Result<Vec<u8>, String> {
    let line = |args: &[&str]| repo::line(root, args).unwrap_or_default();
    let mut state = line(&["rev-parse", "--verify", "--quiet", "HEAD"]);
    state += "\n";
    state += &line(&["symbolic-ref", "-q", "HEAD"]);
    let mut state = state.into_bytes();
    if staged {
        let args = ["diff", "--cached", "--raw", "-z", "--no-abbrev"];
        state.extend(repo::read(root, &[&args[..], &["--no-renames"]].concat())?);
    }
    Ok(state)
}

/// Whether a file of this name usually holds a password or a key.
fn secret_name(path: &[u8]) -> bool {
    let path = String::from_utf8_lossy(path).to_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    let ending = name.rsplit_once('.').map_or("", |(_, e)| e);
    const EXAMPLES: [&str; 5] = ["example", "sample", "template", "dist", "defaults"];
    if name == ".env" || name.starts_with(".env.") || ending == "env" {
        return !EXAMPLES.contains(&ending);
    }
    const NAMES: [&str; 14] = [
        ".netrc",
        "_netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        ".git-credentials",
        ".htpasswd",
        ".dockercfg",
        "credentials",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "auth.json",
    ];
    const ENDINGS: [&str; 11] = [
        "pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "tfvars", "tfstate", "gpg",
    ];
    const DATA: [&str; 9] = [
        "json",
        "yml",
        "yaml",
        "toml",
        "ini",
        "txt",
        "cfg",
        "conf",
        "properties",
    ];
    let word = ["secret", "credential", "password"];
    NAMES.contains(&name)
        || ENDINGS.contains(&ending)
        || DATA.contains(&ending) && word.iter().any(|w| name.contains(w))
}

/// Whether the text has a key in it, whatever the file is called.
fn secret_text(text: &str) -> bool {
    const STARTS: [&str; 12] = [
        "AKIA",
        "ASIA",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "sk-ant-",
        "sk_live_",
        "AIza",
    ];
    let long = |rest: &str| {
        let key = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        rest.chars().take_while(key).count() >= 16
    };
    let key = |start: &&str| {
        text.match_indices(*start)
            .any(|(at, _)| long(&text[at + start.len()..]))
    };
    text.contains("PRIVATE KEY-----") || STARTS.iter().any(key)
}

struct Row<'a> {
    path: &'a [u8],
    /// None for a binary file.
    lines: Option<(u64, u64)>,
}

fn rows(list: &[u8]) -> Vec<Row<'_>> {
    let row = |entry| {
        let mut fields = <[u8]>::splitn(entry, 3, |b| *b == b'\t');
        let mut number = || {
            let text = std::str::from_utf8(fields.next()?).ok()?;
            Some(text.parse().ok())
        };
        let (added, removed) = (number()?, number()?);
        Some(Row {
            path: fields.next()?,
            lines: added.zip(removed),
        })
    };
    let entries = list.split(|b| *b == 0).filter(|e| !e.is_empty());
    entries.filter_map(row).collect()
}

/// The paths among these that an ignore rule matches. One can be in a commit
/// all the same, when somebody added it by force.
fn ignored(root: &Path, rows: &[Row]) -> Result<Vec<Vec<u8>>, String> {
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let mut input = vec![];
    for row in rows {
        input.extend_from_slice(row.path);
        input.push(0);
    }
    let args = ["check-ignore", "--no-index", "-z", "--stdin"];
    match repo::read_with(root, &args, Some(&input)) {
        Ok(found) => Ok(found.split(|b| *b == 0).map(<[u8]>::to_vec).collect()),
        // It fails without a word when there is none.
        Err(e) if e.is_empty() => Ok(vec![]),
        Err(e) => Err(e),
    }
}

fn shown(path: &[u8]) -> String {
    crate::sessions::clean(&String::from_utf8_lossy(path))
}

/// The changes that `what` names, as arguments of `git diff`.
fn changes(root: &Path, what: &[&str]) -> Result<Given, String> {
    // Names of paths are from the top, so that is where to ask.
    let top = repo::line(root, &["rev-parse", "--show-toplevel"]).ok_or("No Git checkout")?;
    let top = Path::new(&top);
    let plain = [
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        // Otherwise the user's settings can put the files of a submodule here,
        // which nothing below looks at.
        "--submodule=short",
    ];
    let mut args = vec!["diff", "--numstat", "-z"];
    args.extend(plain);
    args.extend(what);
    args.push("--");
    let list = repo::read(top, &args)?;
    let rows = rows(&list);
    if rows.is_empty() {
        return Err("There are no changes to describe".into());
    }
    let ignored = ignored(top, &rows)?;
    let mut given = Given::default();
    let mut names = String::new();
    let mut chosen: Vec<&[u8]> = vec![];
    let mut lines = 0;
    let mut hidden = 0;
    for (i, row) in rows.iter().enumerate() {
        let name = shown(row.path);
        if secret_name(row.path) || ignored.iter().any(|p| p == row.path) {
            given.kept_back.push(name);
            continue;
        }
        let size = row.lines.map(|(added, removed)| added + removed);
        if i < NAMES {
            names += &match row.lines {
                Some((added, removed)) => format!("{name} +{added} -{removed}\n"),
                None => format!("{name} (binary)\n"),
            };
        } else {
            hidden += 1;
        }
        if let Some(size) = size.filter(|n| *n <= FILE && lines + n <= ALL)
            && chosen.len() < FILES
        {
            lines += size;
            chosen.push(row.path);
        }
    }
    // A file whose place a folder took. Git would show all in that folder.
    chosen.retain(|path| {
        let inside = |other: &[u8]| {
            other
                .strip_prefix(*path)
                .is_some_and(|r| r.starts_with(b"/"))
        };
        !rows.iter().any(|row| inside(row.path))
    });
    if hidden > 0 {
        names += &format!("and {hidden} more\n");
    }
    let mut text = String::new();
    if !chosen.is_empty() {
        let mut command = repo::attached(top);
        command.args(["--no-optional-locks", "--literal-pathspecs", "diff"]);
        command
            .args(plain)
            .args(["--unified=3", "--src-prefix=a/", "--dst-prefix=b/"]);
        command.args(what).arg("--");
        command.args(chosen.iter().map(|p| OsStr::from_bytes(p)));
        let limits = Limits {
            time: Duration::from_secs(20),
            bytes: 8 << 20,
        };
        match run(&mut command, limits) {
            Ok(out) if out.success => text = String::from_utf8_lossy(&out.stdout).into_owned(),
            Ok(out) => return Err(repo::message(out.stderr.as_bytes())),
            // The names alone still say something.
            Err(Failure::TooLarge) => {}
            Err(Failure::Timeout) => return Err("Git took too long to compare".into()),
            Err(Failure::Missing) => return Err("Could not run git".into()),
            Err(Failure::Other(e)) => return Err(e),
        }
    }
    given.text = format!("Changed files:\n{names}\n");
    let mut paths = chosen.iter();
    let (mut heading, mut name) = ("", String::new());
    let mut whole = HashSet::new();
    for part in files(&text) {
        // Git prints the paths in the order of the list. One that became a
        // link or stopped being one has two parts with the same heading.
        let first = part.lines().next().unwrap_or_default();
        if first != heading {
            name = paths.next().map(|p| shown(p)).unwrap_or_default();
            heading = first;
        }
        if secret_text(part) {
            whole.remove(&name);
            if !given.kept_back.contains(&name) {
                given.kept_back.push(name.clone());
            }
        } else if given.text.len() + part.len().min(PART) <= TOTAL {
            let mut end = part.len().min(PART);
            while !part.is_char_boundary(end) {
                end -= 1;
            }
            given.text += &part[..end];
            if end < part.len() {
                given.text += "\n… (shortened)\n";
            } else if !given.kept_back.contains(&name) {
                whole.insert(name.clone());
            }
        }
    }
    let known = given.kept_back.len() + whole.len();
    given.partly = rows.len().saturating_sub(known);
    // The rules of a file's name say nothing about what a prompt does with it.
    given.text = unnamed(&given.text);
    if !given.kept_back.is_empty() {
        let n = given.kept_back.len();
        given.text += &format!("\n{n} more changed files are not shown.\n");
    }
    Ok(given)
}

/// A comparison in one part for each file.
fn files(diff: &str) -> Vec<&str> {
    let mut starts: Vec<_> = diff
        .match_indices("\ndiff --git ")
        .map(|(i, _)| i + 1)
        .collect();
    if diff.starts_with("diff --git ") {
        starts.insert(0, 0);
    }
    let ends = starts.iter().skip(1).copied().chain([diff.len()]);
    starts.iter().zip(ends).map(|(a, b)| &diff[*a..b]).collect()
}

/// What the next commit records, or the last one with it when it is amended.
pub fn staged(root: &Path, amend: bool) -> Result<Given, String> {
    let mut what = vec!["--cached".to_owned()];
    if amend {
        let parent = repo::line(root, &["rev-parse", "--verify", "--quiet", "HEAD^"]);
        // The first commit of all has none.
        let empty = || repo::line(root, &["hash-object", "-t", "tree", "/dev/null"]);
        what.push(parent.or_else(empty).ok_or("There is no commit to amend")?);
    }
    let what: Vec<_> = what.iter().map(String::as_str).collect();
    let given = changes(root, &what)?;
    let branch = repo::line(root, &["symbolic-ref", "--short", "-q", "HEAD"]);
    let log = [
        "log",
        "--max-count=10",
        "--no-show-signature",
        "--format=%s",
    ];
    // A repository without a commit has none to show.
    let recent = repo::line(root, &log).unwrap_or_default();
    let text = format!(
        "Branch: {}\n\nRecent commits:\n{}\n\n{}",
        branch.unwrap_or_else(|| "none".into()),
        unnamed(&recent),
        given.text
    );
    Ok(Given { text, ..given })
}

/// What the branch adds to `base`, a commit or a reference.
pub fn branch(root: &Path, base: &str) -> Result<Given, String> {
    let since = repo::line(root, &["merge-base", base, "HEAD"]);
    let since = since.ok_or("This branch and the base have no commit in common")?;
    let range = format!("{since}..HEAD");
    let log = [
        "log",
        "--max-count=50",
        "--no-merges",
        "--reverse",
        "--no-show-signature",
        "--format=- %s%n%w(0,2,2)%b",
        &range,
    ];
    let commits = repo::line(root, &log).ok_or("The branch adds no commit to its base")?;
    let mut end = commits.len().min(PART);
    while !commits.is_char_boundary(end) {
        end -= 1;
    }
    let given = changes(root, &[&since, "HEAD"])?;
    let commits = unnamed(&commits[..end]);
    let text = format!("Commits:\n{commits}\n\n{}", given.text);
    Ok(Given { text, ..given })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;
    use std::fs;

    fn repository() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        git(temp.path(), &["init", "-q", "-b", "main"]);
        temp
    }

    fn commit(root: &Path, text: &str) {
        let args = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", text];
        git(root, &args);
    }

    #[test]
    fn files_that_hold_secrets_are_known_by_name_and_by_content() {
        for name in [
            ".env",
            "app/.env.production",
            "prod.env",
            "certs/Server.PEM",
            "id_ed25519",
            "config/secrets.yml",
            "terraform.tfstate",
        ] {
            assert!(secret_name(name.as_bytes()), "{name}");
        }
        for name in [
            ".env.example",
            "src/secret.rs",
            "keys.rs",
            "docs/passwords.md",
            "environment.ts",
        ] {
            assert!(!secret_name(name.as_bytes()), "{name}");
        }
        let token = format!("+token = \"ghp_{}\"", "a1".repeat(18));
        assert!(secret_text(&token));
        assert!(secret_text("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(!secret_text("the prefix ghp_ marks a token"));
    }

    #[test]
    fn a_draft_gets_the_staged_changes_without_ignored_files_and_secrets() {
        let temp = repository();
        let root = temp.path();
        assert!(staged(root, false).is_err());
        commit(root, "Start here");
        fs::write(root.join(".gitignore"), "build/\n").unwrap();
        fs::create_dir(root.join("build")).unwrap();
        fs::write(root.join("build/out"), "IGNORED\n").unwrap();
        fs::write(root.join(".env"), "PASSWORD=NAMED\n").unwrap();
        let key = format!("let key = \"glpat-{}\";\n", "Z9".repeat(10));
        fs::write(root.join("a.rs"), key).unwrap();
        fs::write(root.join("한글 b.rs"), "fn wanted() {}\n").unwrap();
        fs::write(root.join("long.txt"), "LONG\n".repeat(2000)).unwrap();
        fs::write(root.join("bin"), b"\0\x01").unwrap();
        git(root, &["add", "-f", "."]);
        fs::write(root.join("a.rs"), "NOT STAGED\n").unwrap();
        let given = staged(root, false).unwrap();
        for part in [
            "Branch: main",
            "Start here",
            "+fn wanted() {}",
            "한글 b.rs +1 -0",
            "long.txt +2000 -0",
            "bin (binary)",
            "3 more changed files are not shown",
        ] {
            assert!(given.text.contains(part), "{part}\n{}", given.text);
        }
        for part in ["IGNORED", "NAMED", "Z9Z9", "LONG", "NOT STAGED", ".env"] {
            assert!(!given.text.contains(part), "{part}\n{}", given.text);
        }
        assert_eq!(given.kept_back, [".env", "build/out", "a.rs"]);
        // The long one and the binary one.
        assert_eq!(given.partly, 2);
    }

    #[test]
    fn a_folder_in_the_place_of_a_file_shows_nothing_that_is_kept_back() {
        let temp = repository();
        let root = temp.path();
        fs::write(root.join("conf"), "old\n").unwrap();
        fs::write(root.join("link"), "plain\n").unwrap();
        git(root, &["add", "."]);
        commit(root, "One");
        fs::remove_file(root.join("conf")).unwrap();
        fs::create_dir(root.join("conf")).unwrap();
        fs::write(root.join("conf/.env"), "PASSWORD=NAMED\n").unwrap();
        fs::remove_file(root.join("link")).unwrap();
        std::os::unix::fs::symlink("elsewhere", root.join("link")).unwrap();
        let key = format!("glpat-{}\n", "Z9".repeat(10));
        fs::write(root.join("z"), key).unwrap();
        git(root, &["add", "-A"]);
        let given = staged(root, false).unwrap();
        assert!(!given.text.contains("NAMED"), "{}", given.text);
        assert!(given.text.contains("-plain") && given.text.contains("+elsewhere"));
        // A file with two parts does not shift the names after it.
        assert_eq!(given.kept_back, ["conf/.env", "z"]);
        assert_eq!(given.partly, 1);
    }

    #[test]
    fn an_amended_commit_is_described_as_a_whole() {
        let temp = repository();
        let root = temp.path();
        fs::write(root.join("a"), "first\n").unwrap();
        git(root, &["add", "a"]);
        commit(root, "One");
        assert!(staged(root, true).unwrap().text.contains("+first"));
        fs::write(root.join("b"), "second\n").unwrap();
        git(root, &["add", "b"]);
        commit(root, "Two");
        fs::write(root.join("c"), "third\n").unwrap();
        git(root, &["add", "c"]);
        let given = staged(root, true).unwrap();
        assert!(given.text.contains("+second") && given.text.contains("+third"));
        assert!(!given.text.contains("+first"));
        assert!(!staged(root, false).unwrap().text.contains("+second"));
    }

    #[test]
    fn a_branch_is_described_by_what_it_adds() {
        let temp = repository();
        let root = temp.path();
        commit(root, "Base");
        git(root, &["checkout", "-q", "-b", "topic"]);
        assert!(branch(root, "main").is_err());
        fs::write(root.join("a"), "added\n").unwrap();
        git(root, &["add", "a"]);
        commit(root, "Add a\n\nBecause of b.");
        git(root, &["checkout", "-q", "main"]);
        fs::write(root.join("other"), "elsewhere\n").unwrap();
        git(root, &["add", "other"]);
        commit(root, "Unrelated");
        git(root, &["checkout", "-q", "topic"]);
        let given = branch(root, "main").unwrap();
        assert!(given.text.contains("- Add a\n") && given.text.contains("  Because of b."));
        assert!(given.text.contains("+added"));
        assert!(!given.text.contains("elsewhere") && !given.text.contains("Unrelated"));
        assert!(branch(root, "nowhere").is_err());
    }
}
