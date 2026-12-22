//! Ask Git about a text that was read first, so that the numbers are about
//! the lines on screen also while the file is being written.
use super::{Subject, Text, Version};
use crate::{
    changes::{
        git, load, output,
        patch::{Hash, display},
        stream::Output,
    },
    files::Highlight,
    sessions::clean,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    io::{self, BufRead, Read},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use unicode_width::UnicodeWidthStr;

const BYTES: u64 = 8 * 1024 * 1024;
const LINES: usize = 100_000;
const IGNORED: &str = ".git-blame-ignore-revs";

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    /// Empty for lines that are not committed yet.
    pub id: String,
    pub author: String,
    pub time: u64,
    pub summary: String,
    /// The name of the file in this commit.
    pub path: PathBuf,
    /// The version before it, when it changed the file and did not add it.
    pub previous: Option<(String, PathBuf)>,
}

pub enum Update {
    Text(Box<Text>),
    Lines {
        commit: u32,
        /// The commit itself, the first time.
        new: Option<Commit>,
        /// The first line, the number it had, and how many follow.
        parts: Vec<(u32, u32, u32)>,
    },
}

pub struct Source {
    pub print: u64,
    text: Result<(Vec<u8>, bool), String>,
}

/// The text, and a number that changes with it, with HEAD and with the list of
/// ignored commits.
pub fn source(root: &Path, subject: &Subject) -> Source {
    let object = |version: &str| -> Result<(Vec<u8>, bool), String> {
        let mut name = OsString::from(format!("{version}:./"));
        name.push(&subject.path);
        let mut child = git(root)
            .args(["cat-file", "blob"])
            .arg(name)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut bytes = vec![];
        let from = child.stdout.take().expect("piped");
        let read = from.take(BYTES + 1).read_to_end(&mut bytes);
        let more = bytes.len() as u64 > BYTES;
        if more {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        read.map_err(|e| e.to_string())?;
        if !more && !status.success() {
            return Err("The file is not in this version".into());
        }
        Ok((bytes, more))
    };
    let text = match &subject.version {
        Version::Worktree => load::inside(root, &subject.path)
            .and_then(|()| load::content(&root.join(&subject.path), BYTES)),
        Version::Index => object(""),
        Version::Commit(id) => object(id),
    };
    let head = output(root, &["rev-parse", "--verify", "--quiet", "HEAD"]);
    let ignored = load::content(&root.join(IGNORED), BYTES);
    let mut hash = Hash::default();
    match &text {
        Ok((bytes, more)) => hash.add(bytes).add(&[0, u8::from(*more)]),
        Err(error) => hash.add(error.as_bytes()).add(&[1]),
    };
    hash.add(&head.unwrap_or_default());
    hash.add(&ignored.map(|i| i.0).unwrap_or_default());
    Source {
        print: hash.finish(),
        text,
    }
}

pub fn blame(
    root: &Path,
    subject: &Subject,
    source: Source,
    out: &Output<Update>,
) -> Result<bool, String> {
    let (bytes, more) = source.text?;
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return Err("This is a binary file".into());
    }
    if more {
        return Err("This file is too large".into());
    }
    let file = root.join(IGNORED);
    let skips = file.is_file();
    let lines = bytes
        .strip_suffix(b"\n")
        .unwrap_or(&bytes)
        .split(|&b| b == b'\n');
    let mut lines: Vec<_> = lines.map(|l| display(l).0).take(LINES + 1).collect();
    let cut = lines.len() > LINES;
    lines.truncate(LINES);
    if bytes.is_empty() {
        lines.clear();
    }
    let text = Text {
        colours: Highlight::new(&subject.path, lines.iter()),
        widest: lines.iter().map(|l| l.width()).max().unwrap_or(0),
        lines,
        skips,
        cut,
    };
    if !out.send(Update::Text(Box::new(text))) || bytes.is_empty() {
        return Ok(false);
    }
    let ask = |skips: bool, bytes: Vec<u8>| {
        let mut command = git(root);
        command.args([
            "-c",
            "i18n.logOutputEncoding=UTF-8",
            "blame",
            "--incremental",
        ]);
        if skips {
            command.arg("--ignore-revs-file").arg(&file);
        }
        let input = match &subject.version {
            Version::Commit(id) => {
                command.arg(id);
                None
            }
            _ => {
                command.args(["--contents", "-"]);
                Some(bytes)
            }
        };
        command.arg("--").arg(&subject.path);
        out.run(&mut command, input, |from| {
            entries(from, out).map(|_| false)
        })
    };
    match ask(skips, bytes) {
        Err(error) if error.contains("no such path") => Err("No commit has this file yet".into()),
        Err(error) if error.contains("invalid object name") && skips => Err(format!(
            "{IGNORED} has a line that is not a commit: {error}"
        )),
        result => result,
    }
}

fn line(from: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = vec![];
    if from
        .by_ref()
        .take(64 * 1024)
        .read_until(b'\n', &mut bytes)?
        == 0
    {
        return Ok(None);
    }
    if bytes.pop_if(|b| *b == b'\n').is_none() {
        from.skip_until(b'\n')?;
    }
    Ok(Some(bytes))
}

/// A name as Git writes it: quoted when it has unusual bytes.
fn path(field: &[u8]) -> PathBuf {
    OsString::from_vec(crate::changes::patch::name(field)).into()
}

/// `ID ORIGINAL RESULT COUNT`, facts about a commit that is new, and the name
/// of the file at the end.
fn entries(from: &mut impl BufRead, out: &Output<Update>) -> io::Result<()> {
    let mut known: HashMap<String, u32> = HashMap::new();
    while let Some(head) = line(from)? {
        let head = String::from_utf8_lossy(&head).into_owned();
        let mut fields = head.split(' ');
        let id = fields.next().unwrap_or_default().to_owned();
        let mut number = || fields.next()?.parse::<u32>().ok();
        let (Some(original), Some(result), Some(count)) = (number(), number(), number()) else {
            return Err(io::Error::other("Unexpected output of git blame"));
        };
        let mut commit = Commit {
            id: if id.bytes().all(|b| b == b'0') {
                String::new()
            } else {
                id.clone()
            },
            author: String::new(),
            time: 0,
            summary: String::new(),
            path: PathBuf::new(),
            previous: None,
        };
        while let Some(fact) = line(from)? {
            let at = fact.iter().position(|&b| b == b' ').unwrap_or(fact.len());
            let (name, value) = (&fact[..at], fact.get(at + 1..).unwrap_or_default());
            let text = || clean(&String::from_utf8_lossy(value).replace('\t', " "));
            match name {
                b"author" => commit.author = text(),
                b"author-time" => commit.time = text().parse().unwrap_or(0),
                b"summary" => commit.summary = text(),
                b"previous" => {
                    let at = value.iter().position(|&b| b == b' ');
                    commit.previous = at.map(|at| {
                        let id = OsStr::from_bytes(&value[..at]).to_string_lossy();
                        (id.into_owned(), path(&value[at + 1..]))
                    });
                }
                b"filename" => {
                    commit.path = path(value);
                    break;
                }
                _ => {}
            }
        }
        let next = known.len() as u32;
        let index = *known.entry(id).or_insert(next);
        let update = Update::Lines {
            commit: index,
            new: (index == next).then_some(commit),
            parts: vec![(result.saturating_sub(1), original, count)],
        };
        if !out.send(update) {
            return Ok(());
        }
    }
    Ok(())
}
