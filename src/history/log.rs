//! What to list and how `git log` is asked for it.
use super::graph::{Cell, Graph};
use crate::{
    changes::{
        git, output,
        patch::Hash,
        stream::{Output, Stream},
    },
    sessions::clean,
};
use std::{
    io::{self, BufRead, Read},
    path::{Path, PathBuf},
    process::Command,
};

/// Commits kept of one list. A search goes further back.
pub const LIMIT: usize = 100_000;
const FIELD: u64 = 16 * 1024;
const BATCH: usize = 256;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub text: String,
    /// Every branch and tag, or only what is checked out.
    pub all: bool,
}

/// `author:NAME`, `path:NAME` and words of the message.
#[derive(Debug, Default, PartialEq)]
pub struct Terms {
    pub words: Vec<String>,
    pub author: Option<String>,
    pub path: Option<String>,
}

impl Terms {
    pub fn parse(text: &str) -> Self {
        let mut terms = Self::default();
        let mut tokens = vec![String::new()];
        let mut quoted = false;
        for c in text.chars() {
            match c {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => tokens.push(String::new()),
                c => tokens.last_mut().unwrap().push(c),
            }
        }
        for token in tokens.into_iter().filter(|t| !t.is_empty()) {
            let value = |prefix| token.strip_prefix(prefix).map(str::to_owned);
            if let Some(name) = value("author:") {
                terms.author = Some(name).filter(|n| !n.is_empty());
            } else if let Some(path) = value("path:") {
                let path = path.trim_start_matches("./").trim_end_matches('/');
                terms.path = Some(path.to_owned()).filter(|p| !p.is_empty());
            } else {
                terms.words.push(token);
            }
        }
        terms
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What can be the start of a commit ID.
    fn hash(&self) -> Option<&str> {
        let [word] = &self.words[..] else { return None };
        // "added" and "dead" are words, though a commit can begin with them.
        let telling = word.len() >= 7 || word.bytes().any(|b| b.is_ascii_digit());
        let hex = (4..=64).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_hexdigit());
        let hex = hex && telling;
        (hex && self.author.is_none() && self.path.is_none()).then_some(word)
    }
}

/// The text that lists the commits of one file.
pub fn of_path(path: &Path) -> Option<String> {
    let path = path.to_str().filter(|p| !p.contains(['"', '\n', '\r']))?;
    Some(if path.contains(char::is_whitespace) {
        format!("path:\"{path}\"")
    } else {
        format!("path:{path}")
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ref {
    /// What is checked out: a branch, or a commit without one.
    Head(String),
    Branch(String),
    Remote(String),
    Tag(String),
}

#[derive(Debug)]
pub struct Commit {
    pub id: Box<str>,
    pub time: u64,
    pub author: Box<str>,
    pub subject: Box<str>,
    pub refs: Vec<Ref>,
    /// Empty in the results of a search, which are not connected.
    pub graph: Box<[Cell]>,
}

pub enum Update {
    /// The state of the branches and tags that the list belongs to.
    Refs(u64),
    Commits(Vec<Commit>),
}

/// Changes when a branch, a tag or HEAD moves.
pub fn refs(root: &Path) -> u64 {
    let mut hash = Hash::default();
    let format = "--format=%(objectname) %(refname)";
    for args in [
        &[
            "for-each-ref",
            format,
            "refs/heads",
            "refs/tags",
            "refs/remotes",
        ][..],
        &["rev-parse", "--symbolic-full-name", "HEAD"],
        &["rev-parse", "--verify", "--quiet", "HEAD"],
    ] {
        hash.add(&output(root, args).unwrap_or_default()).add(&[0]);
    }
    hash.finish()
}

pub fn start(root: PathBuf, request: Request) -> Stream<Update> {
    Stream::start(move |out| read(&root, &request, out))
}

fn resolve(root: &Path, name: &str) -> Option<String> {
    let name = format!("{name}^{{commit}}");
    let args = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &name,
    ];
    let found = output(root, &args).ok()?;
    Some(String::from_utf8(found).ok()?.trim().to_owned()).filter(|id| !id.is_empty())
}

fn command(root: &Path, request: &Request, terms: &Terms) -> Option<Command> {
    let mut c = git(root);
    c.args([
        "-c",
        "i18n.logOutputEncoding=UTF-8",
        "log",
        "-z",
        "--no-color",
    ]);
    c.args(["--no-show-signature", "--decorate=full"]);
    c.arg("--format=%H%x00%P%x00%at%x00%aN%x00%D%x00%s");
    let found = terms.hash().and_then(|hash| resolve(root, hash));
    if found.is_none() {
        c.args(["--regexp-ignore-case", "--fixed-strings", "--all-match"]);
        c.args(terms.words.iter().map(|w| format!("--grep={w}")));
        c.args(terms.author.iter().map(|a| format!("--author={a}")));
    }
    let path = terms.path.as_ref();
    if path.is_some_and(|p| root.join(p).symlink_metadata().is_ok_and(|m| !m.is_dir())) {
        c.arg("--follow");
    }
    let head = resolve(root, "HEAD");
    match (found, request.all) {
        (Some(id), _) => {
            c.arg(id);
        }
        (None, true) => {
            c.args(["--branches", "--tags", "--remotes"]);
            c.args(head);
        }
        (None, false) => {
            c.arg(head?);
        }
    }
    c.arg("--").args(path);
    Some(c)
}

fn read(root: &Path, request: &Request, out: &Output<Update>) -> Result<bool, String> {
    if !out.send(Update::Refs(refs(root))) {
        return Ok(false);
    }
    let terms = Terms::parse(&request.text);
    let Some(mut command) = command(root, request, &terms) else {
        // A repository without a commit.
        return Ok(false);
    };
    let connected = terms.is_empty() || terms.hash().is_some();
    let mut graph = connected.then(Graph::default);
    out.run(&mut command, None, |from| {
        let (mut batch, mut count) = (vec![], 0);
        while let Some(commit) = commit(from, graph.as_mut())? {
            batch.push(commit);
            count += 1;
            // Show what there is before waiting for more.
            if batch.len() == BATCH || from.buffer().is_empty() || !out.wanted_now(count) {
                if !out.send(Update::Commits(std::mem::take(&mut batch))) {
                    return Ok(true);
                }
                if count >= LIMIT || !out.wanted(count) {
                    return Ok(true);
                }
            }
        }
        out.send(Update::Commits(batch));
        Ok(false)
    })
}

/// A field up to the next zero byte. The rest of a very long one is skipped.
fn field(from: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut bytes = vec![];
    if from.by_ref().take(FIELD).read_until(0, &mut bytes)? == 0 {
        return Ok(None);
    }
    if bytes.pop_if(|b| *b == 0).is_none() {
        from.skip_until(0)?;
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn commit(from: &mut impl BufRead, graph: Option<&mut Graph>) -> io::Result<Option<Commit>> {
    let mut fields = [const { String::new() }; 6];
    for text in &mut fields {
        let Some(found) = field(from)? else {
            return Ok(None);
        };
        *text = found;
    }
    let [id, parents, time, author, refs, subject] = fields;
    let parents: Vec<_> = parents.split(' ').filter(|p| !p.is_empty()).collect();
    let graph = graph.map(|g| g.next(&id, &parents)).unwrap_or_default();
    Ok(Some(Commit {
        time: time.parse().unwrap_or(0),
        author: clean(&author).into(),
        subject: clean(&subject.replace('\t', " ")).into(),
        refs: refs.split(", ").filter_map(named).collect(),
        graph,
        id: id.into(),
    }))
}

fn named(text: &str) -> Option<Ref> {
    if let Some(branch) = text.strip_prefix("HEAD -> refs/heads/") {
        return Some(Ref::Head(clean(branch)));
    }
    if text == "HEAD" {
        return Some(Ref::Head("HEAD".into()));
    }
    if let Some(tag) = text.strip_prefix("tag: refs/tags/") {
        return Some(Ref::Tag(clean(tag)));
    }
    if let Some(branch) = text.strip_prefix("refs/heads/") {
        return Some(Ref::Branch(clean(branch)));
    }
    let remote = text.strip_prefix("refs/remotes/")?;
    (!remote.ends_with("/HEAD")).then(|| Ref::Remote(clean(remote)))
}

/// What the list has no room for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub author: String,
    pub date: String,
    /// Only when somebody else committed it.
    pub committer: Option<String>,
    pub parents: Vec<String>,
    pub message: Vec<String>,
}

pub fn detail(root: &Path, id: &str) -> Result<Detail, String> {
    let bytes = output(
        root,
        &[
            "-c",
            "i18n.logOutputEncoding=UTF-8",
            "log",
            "--max-count=1",
            "--no-color",
            "--no-show-signature",
            "--no-notes",
            "--date=iso",
            "--format=%aN <%aE>%x00%ad%x00%cN <%cE>%x00%cd%x00%p%x00%B",
            id,
            "--",
        ],
    )?;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(256 * 1024)]);
    let mut parts = text.splitn(6, '\0');
    let mut next = || clean(&parts.next().unwrap_or_default().replace(['\n', '\t'], " "));
    let (author, date, committer, committed) = (next(), next(), next(), next());
    let parents = next().split_whitespace().map(str::to_owned).collect();
    let body = text.splitn(6, '\0').nth(5).unwrap_or_default();
    Ok(Detail {
        committer: (committer != author).then(|| format!("{committer}, {committed}")),
        author,
        date,
        parents,
        message: body
            .trim_end()
            .lines()
            .map(|l| clean(&l.replace('\t', "    ")))
            .collect(),
    })
}
