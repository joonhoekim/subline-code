//! List the agents this machine can start, say how they start, and start one
//! in a session.
use super::{Command, telegram::by_the_user};
use crate::{
    agents::{
        catalog, launcher,
        options::{self, NAMES, NEVER, Options},
    },
    project_settings::{Place, Settings, Stores},
    sessions::clean,
};
use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use serde_json::json;
use std::{ffi::OsString, path::Path};

pub(super) const COMMAND: Command = Command {
    usage: "slc agent list [--json]
slc agent start NAME [--prompt TEXT] [OPTIONS] [FOLDER]
slc agent models NAME [--json]
slc agent defaults [NAME] [--repo FOLDER] [--show-values] [--json]
slc agent set NAME OPTION VALUE... [--project | --shared] [--repo FOLDER]
slc agent unset NAME OPTION [--project | --shared] [--repo FOLDER]",
    notes: "agent list shows the coding agents on PATH and those in slc/agents.json in the
configuration folder. agent start opens one in a session of its own and prints
the session number. The folder defaults to the current one.
OPTIONS are --model MODEL, --effort LEVEL, --permissions MODE, and as often as
needed --arg ARGUMENT and --env NAME=VALUE.
agent models asks the agent's own program which models it has.
agent defaults names the variables and hides their values unless --show-values is there.
agent set keeps a default for every project, --project one for this project,
and --shared one in its .slc.toml. OPTION is model, effort, permissions, args or
env.NAME. The nearest file wins, and options of agent start win over all.
Permissions are plan, ask, edits, auto or skip, as far as the agent has them.
With skip it NEVER ASKS PERMISSION, so only the user chooses that or an argument
to the same effect. An agent is refused, unless it is the user's default already.
A shared file only sets model and effort.",
    own_help: false,
    claims: |args| args[0] == "agent" && args.get(1).is_some_and(|a| OPS.iter().any(|op| a == op)),
    run: |args| run(&args[1..]),
};

const OPS: [&str; 6] = ["list", "start", "models", "defaults", "set", "unset"];

fn run(args: &[OsString]) -> Result<()> {
    match args {
        [op] if op == "list" => list(false),
        [op, flag] if op == "list" && flag == "--json" => list(true),
        [op, name, rest @ ..] if op == "start" => start(name, rest),
        [op, name] if op == "models" => models(name, false),
        [op, name, flag] if op == "models" && flag == "--json" => models(name, true),
        [op, rest @ ..] if op == "defaults" => defaults(rest),
        [op, rest @ ..] if op == "set" => change(rest, true),
        [op, rest @ ..] if op == "unset" => change(rest, false),
        _ => Err(super::invalid()),
    }
}

fn list(json: bool) -> Result<()> {
    let (all, problem) = catalog::all();
    if json {
        let rows: Vec<_> = all
            .iter()
            .map(|a| {
                serde_json::json!({
                    "id": a.id,
                    "name": a.name,
                    "command": a.command,
                    "installed": a.installed(),
                    "prompt": a.prompt != catalog::Prompt::None,
                    "resume": !a.resume.is_empty(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        let installed = catalog::catalog();
        for agent in &installed {
            let command = launcher::shown(&agent.command);
            println!("{:<14} {:<16} {command}", agent.id, agent.name);
        }
        if installed.is_empty() {
            let file = catalog::file().unwrap_or_default();
            println!(
                "No known agent on PATH. Add one in {}",
                clean(&file.to_string_lossy())
            );
        }
    }
    if let Some(problem) = problem {
        bail!(clean(&problem));
    }
    Ok(())
}

fn start(name: &OsString, args: &[OsString]) -> Result<()> {
    let mut prompt = None;
    let mut folder = None;
    let mut chosen = Options::default();
    let mut own_args: Option<Vec<String>> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--prompt" && prompt.is_none() {
            let text = rest.next().ok_or_else(super::invalid)?;
            prompt = Some(text.to_str().context("Use a UTF-8 prompt")?);
        } else if let Some(option) = arg.to_str().and_then(|a| a.strip_prefix("--"))
            && ["model", "effort", "permissions", "arg", "env"].contains(&option)
        {
            let text = rest.next().and_then(|t| t.to_str());
            let text = text.with_context(|| format!("--{option} needs UTF-8 text"))?;
            let result = match option {
                "arg" => {
                    own_args.get_or_insert_default().push(text.into());
                    Ok(())
                }
                "env" => {
                    let (name, value) = text.split_once('=').context("Use --env NAME=VALUE")?;
                    chosen.set(&format!("env.{name}"), Some(vec![value.into()]))
                }
                _ => chosen.set(option, Some(vec![text.into()])),
            };
            result.map_err(Error::msg)?;
        } else if folder.is_none() && !arg.as_encoded_bytes().starts_with(b"--") {
            folder = Some(Path::new(arg));
        } else {
            return Err(super::invalid());
        }
    }
    let folder = folder.unwrap_or(Path::new("."));
    let root = folder
        .canonicalize()
        .with_context(|| format!("Folder unavailable: {}", folder.display()))?;
    let (active, mut trees) = super::discover(&root)?;
    let tree = trees.swap_remove(active);
    chosen.args = own_args;
    let (agents, problem) = catalog::all();
    let Some(agent) = agents.iter().find(|a| Some(a.id.as_str()) == name.to_str()) else {
        let names: Vec<_> = agents.iter().map(|a| a.id.as_str()).collect();
        let note = problem.map(|p| format!(" ({p})")).unwrap_or_default();
        bail!(
            "Unknown agent {:?}. Use one of {}{}",
            clean(&name.to_string_lossy()),
            names.join(", "),
            clean(&note)
        );
    };
    let settings = Stores::user().load(&tree.project);
    settings.readable().map_err(|e| anyhow!(clean(&e)))?;
    let below = settings.agent(&agent.id);
    let options = chosen.clone().over(&below);
    let launch = options
        .launch(agent, prompt.unwrap_or_default())
        .map_err(|e| anyhow!(clean(&e)))?;
    may_skip(agent, &chosen, &below)?;
    let id =
        launcher::start(agent, &tree.project, &root, launch).map_err(|e| anyhow!(clean(&e)))?;
    println!("#{id}");
    if options.skips(agent) {
        eprintln!("{} {NEVER}", clean(&agent.name));
    }
    Ok(())
}

/// Refuse an agent that chooses for another one to ask nobody. A default of the
/// user that says so already is their choice.
pub(super) fn may_skip(agent: &catalog::Agent, chosen: &Options, below: &Options) -> Result<()> {
    if !chosen.adds_skipping(below, agent) || by_the_user().is_ok() {
        return Ok(());
    }
    let default = match options::abilities(agent).mode(options::SKIP) {
        Some(mode) => format!("permissions {}", mode.id),
        None => "args ARGUMENT".into(),
    };
    bail!(
        "{} would never ask for permission with this, and only the user chooses that. Ask them. They can make it the default with slc agent set {} {default}, or give this command in a shell of their own",
        clean(&agent.name),
        clean(&agent.id)
    )
}

fn find(name: &OsString) -> Result<catalog::Agent> {
    catalog::find(name.to_str().context("Expected UTF-8 text")?).map_err(|e| anyhow!(clean(&e)))
}

fn models(name: &OsString, as_json: bool) -> Result<()> {
    let agent = find(name)?;
    let models = match options::models(&agent) {
        Some(result) => result.map_err(|e| anyhow!(clean(&e)))?,
        None => bail!(
            "{} has no command that lists its models. Any name it knows works",
            clean(&agent.name)
        ),
    };
    if as_json {
        let rows: Vec<_> = models
            .iter()
            .map(|m| json!({"model": m.name, "effort": m.efforts}))
            .collect();
        println!("{:#}", json!(rows));
        return Ok(());
    }
    for model in models {
        let line = format!("{:<32} {}", model.name, model.efforts.join(", "));
        println!("{}", clean(line.trim_end()));
    }
    Ok(())
}

fn source(settings: &Settings, id: &str, option: &str) -> &'static str {
    match settings.agent_source(id, option) {
        Some(Place::Private) => "project",
        Some(Place::Shared) => "shared",
        Some(Place::Everywhere) => "every project",
        None => "default",
    }
}

/// A variable often holds a key or a token.
fn variable(option: &str) -> bool {
    option.starts_with("env.")
}

fn defaults(args: &[OsString]) -> Result<()> {
    let (mut repo, mut name) = (Path::new("."), None);
    let (mut as_json, mut values) = (false, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--repo" {
            repo = Path::new(args.next().context("--repo needs a folder")?);
        } else if arg == "--json" {
            as_json = true;
        } else if arg == "--show-values" {
            values = true;
        } else if name.is_none() && !arg.as_encoded_bytes().starts_with(b"-") {
            name = Some(arg);
        } else {
            return Err(super::invalid());
        }
    }
    let (active, mut trees) = super::discover(repo)?;
    let settings = Stores::user().load(&trees.swap_remove(active).project);
    let agents = match name {
        Some(name) => vec![find(name)?],
        None => catalog::all().0,
    };
    let mut rows = vec![];
    for agent in &agents {
        let options = settings.agent(&agent.id);
        if name.is_none() && options.is_empty() {
            continue;
        }
        let names = NAMES.into_iter().map(str::to_owned);
        let names = names.chain(options.env.keys().map(|k| format!("env.{k}")));
        let set: Vec<_> = names
            .filter_map(|n| Some((options.text(&n)?, source(&settings, &agent.id, &n), n)))
            .collect();
        if as_json {
            let abilities = options::abilities(agent);
            let modes: Vec<_> = abilities
                .modes
                .iter()
                .map(|m| json!({"id": m.id, "label": m.label(), "skips_questions": m.skips()}))
                .collect();
            let values: serde_json::Map<_, _> = set
                .iter()
                .map(|(value, source, name)| {
                    let row = match values || !variable(name) {
                        true => json!({"value": value, "source": source}),
                        false => json!({"value": null, "hidden": true, "source": source}),
                    };
                    (name.clone(), row)
                })
                .collect();
            let row = json!({
                "agent": agent.id,
                "options": values,
                "takes": {
                    "model": abilities.takes("model"),
                    "effort": abilities.efforts,
                    "permissions": modes,
                },
            });
            rows.push(row);
            continue;
        }
        println!("{}  ·  {}", agent.id, options.summary(agent));
        for (value, source, name) in set {
            let value = match value.as_str() {
                _ if !values && variable(&name) => "(hidden)".into(),
                "" => "the agent's own default".into(),
                text => clean(text),
            };
            println!("  {name:<12} {value}  ({source})");
        }
        if name.is_some() {
            for mode in options::abilities(agent).modes {
                println!("  permissions {:<6} {}", mode.id, mode.label());
            }
        }
        if let Err(e) = options.check(agent) {
            eprintln!("slc: {}", clean(&e));
        }
        rows.push(json!(null));
    }
    if as_json {
        println!("{:#}", json!(rows));
    } else if rows.is_empty() {
        println!("Every agent starts with its own defaults");
    }
    let about = |key: &str| key.starts_with("agents");
    for problem in &settings.problems {
        if problem.key.as_deref().is_some_and(about) {
            eprintln!("slc: {}", clean(&problem.to_string()));
        }
    }
    Ok(())
}

fn change(args: &[OsString], set: bool) -> Result<()> {
    let (mut repo, mut place) = (Path::new("."), None);
    let mut words = vec![];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let text = arg.to_str().context("Expected UTF-8 text")?;
        match text {
            "--repo" => repo = Path::new(args.next().context("--repo needs a folder")?),
            "--project" | "--shared" => {
                ensure!(place.is_none(), "Use one of --project and --shared");
                place = Some(match text {
                    "--shared" => Place::Shared,
                    _ => Place::Private,
                });
            }
            // Everything after it is a value, whatever it starts with.
            "--" => {
                for arg in args.by_ref() {
                    words.push(arg.to_str().context("Expected UTF-8 text")?.to_owned());
                }
            }
            _ if text.starts_with("--") => {
                bail!("Unexpected {text}. Put a value like this after --")
            }
            _ => words.push(text.to_owned()),
        }
    }
    let [name, option, values @ ..] = &words[..] else {
        return Err(super::invalid());
    };
    ensure!(set != values.is_empty(), super::invalid());
    let agent = find(&name.into())?;
    let project = match place {
        None => repo.to_owned(),
        Some(_) => {
            let (active, mut trees) = super::discover(repo)?;
            trees.swap_remove(active).project
        }
    };
    let place = place.unwrap_or(Place::Everywhere);
    let values = set.then(|| values.to_vec());
    // Else an agent could make the default that `may_skip` accepts.
    let mut alone = Options::default();
    if alone.set(option, values.clone()).is_ok() && alone.adds_skipping(&Options::default(), &agent)
    {
        by_the_user()?;
    }
    let changed = Stores::user().change_agent(&project, place, &agent.id, |options| {
        options.set(option, values)?;
        // Only the option named here. Another one may be for a newer version.
        let mut one = Options::default();
        if let Some(value) = options.text(option).filter(|_| option != "args") {
            one.set(option, Some(vec![value]))?;
        }
        one.check(&agent)?;
        if options.skips(&agent) {
            eprintln!("{} {NEVER} with this", clean(&agent.name));
        }
        Ok(())
    });
    changed.map_err(|e| anyhow!(clean(&e)))
}
