use crate::{cli, projects::Tree, sessions::clean, tasks};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fs::OpenOptions,
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};
use subline_core::artifacts::{Entry, Library, New};

const HELP: &str = "Usage: slc artifact save FILE [--kind html|png|text|json] [--title TEXT] [--note TEXT] [--parent ID]
       slc artifact list [QUERY]
       slc artifact show ID
       slc artifact read ID
       slc artifact open ID
       slc artifact ask ID [--timeout SECONDS] [--inline]
       slc artifact remove ID --yes

Use - for stdin. Saves accept up to 8 MiB. List searches titles and notes in
this project. Read writes original bytes. Open displays a snapshot. Ask opens
saved HTML and returns the submitted JSON, saving it as a child artifact.
SUBLINE_CODE_ARTIFACT_BYTES sets the total storage quota in bytes.";

pub fn library() -> Result<Library> {
    let mut lib = Library::open(&tasks::state_dir()?.join("artifacts"))?;
    if let Some(value) = env::var_os("SUBLINE_CODE_ARTIFACT_BYTES") {
        lib.set_quota(
            value
                .to_string_lossy()
                .parse()
                .context("invalid SUBLINE_CODE_ARTIFACT_BYTES")?,
        );
    }
    Ok(lib)
}

fn metadata(e: &Entry) -> Value {
    json!({
        "id": e.id, "parent": e.parent, "sha256": e.sha256, "size": e.size,
        "title": e.title, "kind": e.kind, "note": e.note, "created": e.created,
        "project": e.project.to_string_lossy(), "worktree": e.worktree.to_string_lossy(),
        "revision": e.revision, "session": e.session
    })
}

fn bounded(input: impl Read) -> Result<Vec<u8>> {
    const MAX: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    input.take(MAX + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX, "artifact exceeds 8 MiB");
    Ok(bytes)
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn infer(path: &Path, bytes: &[u8]) -> &'static str {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match ext.as_str() {
        "htm" | "html" => "html",
        "png" => "png",
        "json" => "json",
        "txt" => "text",
        _ if bytes.starts_with(PNG) => "png",
        _ => {
            let start = std::str::from_utf8(bytes).unwrap_or_default().trim_start();
            if ["<!doctype html", "<html"].iter().any(|tag| {
                start
                    .get(..tag.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(tag))
            }) {
                "html"
            } else if start.starts_with(['{', '[']) && validate("json", bytes).is_ok() {
                "json"
            } else {
                "text"
            }
        }
    }
}

// Check the container here. The terminal decodes the pixels before display.
fn check_png(bytes: &[u8]) -> Result<()> {
    let mut chunks = bytes.strip_prefix(PNG).context("invalid PNG signature")?;
    let mut data = false;
    let mut first = true;
    while chunks.len() >= 12 {
        let len = u32::from_be_bytes(chunks[..4].try_into()?) as usize;
        ensure!(len <= chunks.len() - 12, "truncated PNG chunk");
        let tag = &chunks[4..8];
        if first {
            ensure!(tag == b"IHDR" && len == 13, "invalid PNG header");
            let width = u32::from_be_bytes(chunks[8..12].try_into()?);
            let height = u32::from_be_bytes(chunks[12..16].try_into()?);
            ensure!(
                (1..=16 * 1024 * 1024).contains(&(u64::from(width) * u64::from(height))),
                "invalid or oversized PNG dimensions"
            );
            first = false;
        }
        ensure!(tag != b"acTL", "expected a static PNG");
        data |= tag == b"IDAT" && len > 0;
        chunks = &chunks[len + 12..];
        if tag == b"IEND" {
            ensure!(data && len == 0 && chunks.is_empty(), "invalid PNG data");
            return Ok(());
        }
    }
    bail!("incomplete PNG")
}

fn validate(kind: &str, bytes: &[u8]) -> Result<()> {
    match kind {
        "png" => check_png(bytes)?,
        "json" => {
            let text = std::str::from_utf8(bytes).context("expected UTF-8")?;
            serde_json::from_str::<serde::de::IgnoredAny>(text).context("invalid JSON")?;
        }
        "html" | "text" => {
            std::str::from_utf8(bytes).context("expected UTF-8")?;
            ensure!(kind != "html" || !bytes.is_empty(), "empty HTML");
        }
        _ => bail!("expected html, png, text or json"),
    }
    Ok(())
}

fn save(
    lib: &mut Library,
    tree: &Tree,
    kind: &str,
    title: &str,
    note: &str,
    parent: Option<i64>,
    bytes: &[u8],
) -> Result<Entry> {
    let revision = tree
        .git
        .then(|| {
            Command::new("git")
                .current_dir(&tree.root)
                .args(["rev-parse", "--verify", "HEAD"])
                .output()
                .ok()
        })
        .flatten()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    let session = subline_terminal_proto::env::own_session().map(|id| id.0.to_string());
    lib.save(
        New {
            project: &tree.project,
            worktree: &tree.root,
            kind,
            title,
            note,
            parent,
            revision: revision.as_deref(),
            session: session.as_deref(),
        },
        bytes,
    )
}

fn string(arg: &OsString) -> Result<&str> {
    arg.to_str().context("expected UTF-8 argument")
}

fn id(arg: &OsString) -> Result<i64> {
    string(arg)?
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .context("expected positive artifact ID")
}

pub(crate) fn import(
    lib: &mut Library,
    tree: &Tree,
    path: &Path,
    mut args: &[OsString],
) -> Result<Entry> {
    let default_title = if path == Path::new("-") {
        "stdin".into()
    } else {
        path.file_name().context(HELP)?.to_string_lossy()
    };
    let mut title = default_title.as_ref();
    let mut note = "";
    let mut parent = None;
    let mut kind = None;
    while let [flag, value, rest @ ..] = args {
        match string(flag)? {
            "--kind" => kind = Some(string(value)?),
            "--title" => title = string(value)?,
            "--note" => note = string(value)?,
            "--parent" => parent = Some(id(value)?),
            _ => bail!(HELP),
        }
        args = rest;
    }
    ensure!(args.is_empty(), HELP);
    ensure!(
        matches!(kind, None | Some("html" | "png" | "text" | "json")),
        "expected html, png, text or json"
    );
    ensure!(!title.trim().is_empty(), "missing title");
    let bytes = if path == Path::new("-") {
        bounded(io::stdin().lock())?
    } else {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(path)?;
        ensure!(
            file.metadata()?.is_file(),
            "choose a regular file or use - for stdin"
        );
        bounded(file)?
    };
    let kind = kind.unwrap_or_else(|| infer(path, &bytes));
    validate(kind, &bytes)?;
    save(lib, tree, kind, title, note, parent, &bytes)
}

pub fn viewer() -> Command {
    let bin = env::var_os("SUBLINE_TERMINAL_BIN")
        .filter(|s| Path::new(s).is_absolute())
        .unwrap_or_else(|| "subline-terminal".into());
    Command::new(bin)
}

fn terminal(entry: &Entry, bytes: &[u8], ask: Option<&[OsString]>) -> Result<Vec<u8>> {
    let mut command = viewer();
    if entry.kind == "png" {
        command.arg("image");
    } else {
        command.arg("web");
        if ask.is_some() {
            command.arg("--wait");
        }
        command.arg("--title").arg(clean(&entry.title));
    }
    if let Some(mut args) = ask {
        command.stdout(Stdio::piped());
        while !args.is_empty() {
            match args {
                [flag, rest @ ..] if flag == "--inline" => {
                    command.arg(flag);
                    args = rest;
                }
                [flag, value, rest @ ..] if flag == "--timeout" => {
                    ensure!(
                        string(value)?.parse::<u64>()? > 0,
                        "expected positive timeout"
                    );
                    command.arg(flag).arg(value);
                    args = rest;
                }
                _ => bail!(HELP),
            }
        }
    }
    let mut child = command
        .arg("-")
        .stdin(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("starting subline-terminal")?;
    let mut stdin = child.stdin.take().context("missing child stdin")?;
    // Drain replies concurrently so neither pipe can block the other.
    let (sent, reply) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(bytes));
        let reply = child.stdout.take().map(bounded).transpose();
        (writer.join(), reply)
    });
    let status = child.wait()?;
    ensure!(status.success(), "subline-terminal exited with {status}");
    sent.map_err(|_| anyhow::anyhow!("document writer failed"))??;
    Ok(reply?.unwrap_or_default())
}

fn printable(c: char) -> bool {
    !c.is_control() || matches!(c, '\n' | '\t')
}

fn output(bytes: &[u8], tty: bool, mut out: impl Write) -> Result<()> {
    if tty {
        ensure!(
            std::str::from_utf8(bytes).is_ok_and(|s| s.chars().all(printable)),
            "unsafe terminal output, pipe artifact read or use artifact open"
        );
    }
    out.write_all(bytes)?;
    Ok(())
}

pub fn run(args: &[OsString]) -> Result<()> {
    if args.is_empty() || args.iter().take(2).any(|s| s == "--help" || s == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let (active, trees) = cli::discover(Path::new("."))?;
    let tree = &trees[active];
    let project = &tree.project;
    let mut lib = library()?;
    match args {
        [cmd, file, rest @ ..] if cmd == "save" => println!(
            "{}",
            metadata(&import(&mut lib, tree, Path::new(file), rest)?)
        ),
        [cmd, rest @ ..] if cmd == "list" && rest.len() <= 1 => {
            let query = rest.first().map(string).transpose()?.unwrap_or("");
            let entries = lib.list(project, query, usize::MAX)?;
            println!("{}", Value::Array(entries.iter().map(metadata).collect()));
        }
        [cmd, key] if cmd == "show" => println!("{}", metadata(&lib.get(project, id(key)?)?)),
        [cmd, key, yes] if cmd == "remove" && yes == "--yes" => lib.remove(project, id(key)?)?,
        [cmd, key] if cmd == "read" => output(
            &lib.read(project, id(key)?)?,
            io::stdout().is_terminal(),
            io::stdout().lock(),
        )?,
        [cmd, key, rest @ ..] if cmd == "ask" || (cmd == "open" && rest.is_empty()) => {
            let entry = lib.get(project, id(key)?)?;
            let bytes = lib.read(project, entry.id)?;
            validate(&entry.kind, &bytes)?;
            if cmd == "ask" {
                ensure!(entry.kind == "html", "ask requires an HTML artifact");
                let reply = terminal(&entry, &bytes, Some(rest))?;
                validate("json", &reply)?;
                let title = format!("Response to {}", entry.title);
                if let Err(err) = save(&mut lib, tree, "json", &title, "", Some(entry.id), &reply) {
                    eprintln!("Warning: response was not saved: {err:#}");
                }
                io::stdout().write_all(&reply)?;
            } else if matches!(entry.kind.as_str(), "html" | "png") {
                terminal(&entry, &bytes, None)?;
            } else {
                let text: String = std::str::from_utf8(&bytes)?
                    .chars()
                    .filter(|&c| printable(c))
                    .collect();
                io::stdout().write_all(text.as_bytes())?;
            }
        }
        _ => bail!(HELP),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_limit_and_validation() {
        assert!(bounded(io::repeat(0)).is_err());
        assert!(validate("json", b"{bad}").is_err());
        assert!(validate("text", &[0xff]).is_err());
        assert!(validate("html", &[]).is_err());
        assert!(validate("png", PNG).is_err());
        assert_eq!(infer(Path::new("-"), b"  <!DOCTYPE html>"), "html");
        assert_eq!(infer(Path::new("-"), b" [1]"), "json");
        assert_eq!(infer(Path::new("a.JSON"), b"bad"), "json");
    }

    #[test]
    fn raw_output_checks_before_writing() {
        let mut out = Vec::new();
        for bytes in [b"abc\x1b[2J".as_slice(), &[255], "x\u{9b}".as_bytes()] {
            assert!(output(bytes, true, &mut out).is_err());
            assert!(out.is_empty());
            output(bytes, false, &mut out).unwrap();
            assert_eq!(out, bytes);
            out.clear();
        }
        output(b"a\nb\t", true, &mut out).unwrap();
        assert_eq!(out, b"a\nb\t");
    }

    #[test]
    fn imports_preserve_exact_bytes_and_parent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(&dir.path().join("artifacts"))?;
        let tree = Tree {
            folder: None,
            project: dir.path().into(),
            root: dir.path().into(),
            git: false,
            branch: String::new(),
        };
        let file = dir.path().join("form.html");
        std::fs::write(&file, "<form></form>")?;
        let form = import(&mut lib, &tree, &file, &[])?;
        let reply = b" { \"accepted\": true }\n";
        std::fs::write(&file, reply)?;
        let entry = import(
            &mut lib,
            &tree,
            &file,
            &[
                "--kind".into(),
                "json".into(),
                "--parent".into(),
                form.id.to_string().into(),
            ],
        )?;
        assert_eq!(metadata(&entry)["parent"], form.id);
        assert_eq!(entry.sha256.len(), 64);
        assert_eq!(lib.read(dir.path(), entry.id)?, reply);
        Ok(())
    }
}
