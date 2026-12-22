//! The shared project list, and what one project sets for itself.
use super::{Command, terminal};
use crate::{
    discovery,
    instructions::Work,
    project_settings::{self as settings, KEYS, Settings, Source, Stores, Value},
    registry,
    sessions::clean,
};
use anyhow::{Context, Error, Result, bail, ensure};
use serde_json::{Map, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(super) const COMMAND: Command = Command {
    about: "Add, find and remove projects, and change their settings",
    usage: "slc project add FOLDER
slc project scan FOLDER
slc project add --recursive FOLDER
slc project remove FOLDER
slc project list
slc project settings [list] [--repo FOLDER] [--json]
slc project settings get KEY [--repo FOLDER] [--json]
slc project settings set KEY VALUE... [--repo FOLDER] [--shared]
slc project settings unset KEY [--repo FOLDER] [--shared]
slc project settings approve KEY [--repo FOLDER] [--text TEXT]",
    notes: "project settings list names every key with its value, source and meaning.
Values go to your own file. --shared writes .slc.toml in the main checkout,
which a team can commit. Your own values win. A variable is env.NAME.
Commands, variables and instructions.NAME in .slc.toml wait until you approve
their exact text.",
    own_help: false,
    claims: |args| args[0] == "project",
    run,
};

fn print(paths: Vec<PathBuf>) {
    for path in paths {
        println!("{}", clean(&path.to_string_lossy()));
    }
}

fn scan(dir: &OsString) -> Result<Vec<PathBuf>> {
    Ok(discovery::scan(Path::new(dir), &Default::default())?)
}

fn run(args: &[OsString]) -> Result<()> {
    match &args[1..] {
        [cmd, rest @ ..] if cmd == "settings" => settings_command(rest)?,
        [cmd] if cmd == "list" => print(registry::read()?),
        [cmd, dir] if cmd == "add" => {
            registry::add(Path::new(dir))?;
        }
        [cmd, dir] if cmd == "scan" => print(scan(dir)?),
        [cmd, flag, dir] if cmd == "add" && flag == "--recursive" => {
            let paths = scan(dir)?;
            ensure!(!paths.is_empty(), "No Git repositories found");
            registry::import(&paths)?;
        }
        [cmd, dir] if cmd == "remove" => {
            registry::remove(Path::new(dir))?;
        }
        _ => return Err(super::invalid()),
    }
    Ok(())
}

fn settings_command(args: &[OsString]) -> Result<()> {
    let mut repo = Path::new(".");
    let (mut as_json, mut shared, mut text) = (false, false, None);
    let mut words = vec![];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str().context("Expected UTF-8 text")? {
            "--repo" => repo = Path::new(args.next().context("--repo needs a folder")?),
            "--json" => as_json = true,
            "--shared" => shared = true,
            "--text" => {
                let given = args.next().and_then(|s| s.to_str());
                text = Some(given.context("--text needs the text")?);
            }
            // Everything after it is a value, whatever it starts with.
            "--" => {
                for arg in args.by_ref() {
                    words.push(arg.to_str().context("Expected UTF-8 text")?.to_owned());
                }
            }
            word if word.starts_with("--") => {
                bail!("Unexpected {word}. Put a value like this after --")
            }
            word => words.push(word.to_owned()),
        }
    }
    let (active, mut trees) = super::discover(repo)?;
    let project = trees.swap_remove(active).project;
    let stores = Stores::user();
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    match words[..] {
        [] | ["list"] => list(&stores.load(&project), &stores, as_json),
        ["get", name] => get(&stores.load(&project), name, as_json),
        ["set", name, ref values @ ..] if !values.is_empty() => {
            let values: Vec<_> = values.iter().map(|s| s.to_string()).collect();
            let value = if name.starts_with("env.") {
                ensure!(values.len() == 1, "Expected one value");
                Value::Text(values[0].clone())
            } else {
                let key =
                    settings::find(name).ok_or_else(|| Error::msg(settings::unknown(name)))?;
                Value::parse(key.kind, &values).map_err(Error::msg)?
            };
            stores
                .change(&project, shared, name, Some(value))
                .map_err(Error::msg)
        }
        ["unset", name] => stores
            .change(&project, shared, name, None)
            .map_err(Error::msg),
        ["approve", name] => {
            let instruction = name.strip_prefix("instructions.");
            ensure!(
                matches!(name, "setup" | "archive" | "env")
                    || instruction.is_some_and(|n| Work::find(n).is_some()),
                "Only setup, archive, env and instructions.NAME need approval"
            );
            match stores.load(&project).unapproved(name) {
                Some(waiting) => settle(&stores, &project, name, &waiting, text),
                None => bail!("Nothing in .slc.toml waits for approval under {name}"),
            }
        }
        _ => Err(super::invalid()),
    }
}

/// Approve a text from the repository: with a flag that repeats it, or by an
/// answer on the terminal.
pub(super) fn settle(
    stores: &Stores,
    project: &Path,
    key: &str,
    text: &str,
    given: Option<&str>,
) -> Result<()> {
    if let Some(given) = given {
        ensure!(
            given == text,
            "The text does not match .slc.toml. Read it with slc project settings get {key}"
        );
    } else {
        eprintln!("The repository's .slc.toml sets {key} to:\n");
        terminal::quote(text);
        eprintln!();
        if !terminal::present() {
            bail!(
                "The user has not approved it. They can do so with \
                 slc project settings approve {key} in a terminal"
            );
        }
        ensure!(terminal::agrees("Approve this text?")?, "Not approved");
    }
    stores.approve(project, key, text).map_err(Error::msg)
}

fn entry(all: &Settings, key: &'static settings::Key) -> serde_json::Value {
    let (value, source) = all.value(key.name);
    let mut entry = json!({
        "key": key.name,
        "kind": key.kind.name(),
        "description": key.description,
        "default": key.default,
        "example": key.example,
        "value": value.map(Value::json),
        "source": source.name(),
        "needs_approval": all.unapproved(key.name).is_some(),
    });
    if key.name == "env" {
        let variables = all.variables();
        let values: Map<_, _> = variables
            .iter()
            .map(|(name, (value, _))| (name.clone(), value.as_str().into()))
            .collect();
        let sources: Map<_, _> = variables
            .iter()
            .map(|(name, (_, source))| (name.clone(), source.name().into()))
            .collect();
        entry["value"] = if values.is_empty() {
            serde_json::Value::Null
        } else {
            values.into()
        };
        entry["sources"] = sources.into();
    }
    entry
}

fn get(all: &Settings, name: &str, as_json: bool) -> Result<()> {
    if let Some(variable) = name.strip_prefix("env.") {
        let variables = all.variables();
        let (value, source) = variables
            .get(variable)
            .with_context(|| format!("{name} is not set"))?;
        if as_json {
            println!(
                "{:#}",
                json!({"key": name, "value": value, "source": source.name()})
            );
        } else {
            println!("{value}");
        }
        return Ok(());
    }
    let key = settings::find(name).ok_or_else(|| Error::msg(settings::unknown(name)))?;
    if as_json {
        println!("{:#}", entry(all, key));
    } else if name == "env" {
        for (name, (value, _)) in all.variables() {
            println!("{name}={value}");
        }
    } else {
        match all.value(name).0 {
            Some(Value::List(list)) => list.iter().for_each(|item| println!("{item}")),
            Some(value) => println!("{}", value.display()),
            None if key.default != "none" => println!("{}", key.default),
            None => {}
        }
    }
    Ok(())
}

fn list(all: &Settings, stores: &Stores, as_json: bool) -> Result<()> {
    let private = stores.private(&all.project).map_err(Error::msg)?;
    let shared = all.project.join(settings::SHARED);
    if as_json {
        let problem = |p: &settings::Problem| {
            json!({
                "file": p.file.as_ref().map(|f| f.to_string_lossy()),
                "line": p.line,
                "key": p.key,
                "message": p.message,
            })
        };
        let out = json!({
            "project": all.project.to_string_lossy(),
            "private": private.to_string_lossy(),
            "shared": shared.to_string_lossy(),
            "settings": KEYS.iter().map(|k| entry(all, k)).collect::<Vec<_>>(),
            "problems": all.problems.iter().map(problem).collect::<Vec<_>>(),
            "unknown": all.unknown().map(problem).collect::<Vec<_>>(),
        });
        println!("{out:#}");
        return Ok(());
    }
    println!("Project  {}", clean(&all.project.to_string_lossy()));
    println!("Private  {}", clean(&private.to_string_lossy()));
    println!("Shared   {}\n", clean(&shared.to_string_lossy()));
    for key in KEYS {
        let mut rows = vec![];
        if key.name == "env" {
            for (name, (value, source)) in all.variables() {
                rows.push(format!("{name}={value}  ({})", source.name()));
            }
        } else if let (Some(value), source) = all.value(key.name) {
            let text = match value.display() {
                text if text.is_empty() => "nothing".into(),
                text => text,
            };
            rows.extend(text.lines().map(str::to_owned));
            if let Some(last) = rows.last_mut() {
                *last += &format!("  ({})", source.name());
            }
        }
        if rows.is_empty() {
            rows.push(format!("{}  ({})", key.default, Source::Default.name()));
        }
        println!("{:<15} {}", key.name, rows.join("\n                "));
        if all.unapproved(key.name).is_some() {
            let hint = "Not approved. Use slc project settings approve";
            println!("                {hint} {}", key.name);
        }
        println!("                {}", key.description);
    }
    for problem in all.problems.iter().chain(all.unknown()) {
        eprintln!("slc: {}", clean(&problem.to_string()));
    }
    Ok(())
}
