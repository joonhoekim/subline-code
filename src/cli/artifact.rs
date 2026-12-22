//! Snapshots saved for a project.
use super::Command;
use crate::artifacts::{
    id, import, library, metadata, output, printable, save, string, terminal, validate,
};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    path::Path,
};

pub(super) const COMMAND: Command = Command {
    about: "Save files and pages, and show them again",
    usage: "slc artifact --help",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "artifact",
    run: |args| run(&args[1..]),
};

pub(crate) const HELP: &str = "Usage: slc artifact save FILE [--kind html|png|text|json] [--title TEXT] [--note TEXT] [--parent ID]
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

fn run(args: &[OsString]) -> Result<()> {
    if args.is_empty() || args.iter().take(2).any(|s| s == "--help" || s == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let (active, trees) = super::discover(Path::new("."))?;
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
