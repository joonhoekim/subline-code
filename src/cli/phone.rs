//! `slc phone`: what may be started from a phone, and the start itself for the
//! page of `subline-terminal serve`.
use super::{Command, telegram::by_the_user, words, worktree::read};
use crate::{
    notify::place,
    phone::{self, instruction},
    sessions::clean,
    tasks::state_dir,
};
use anyhow::{Context, Result, bail};
use std::ffi::OsString;

pub(super) const COMMAND: Command = Command {
    about: "Choose what a phone may start",
    usage: "slc phone projects [add FOLDER | remove FOLDER] [--agent NAME]",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "phone",
    run: |args| run(&args[1..]),
};

const HELP: &str = "Choose what a phone may start, from the Telegram bot (slc telegram) and
from the page of subline-terminal serve --start. Nothing is allowed at first.

slc phone projects [--json]        list where a phone may start an agent
slc phone projects add FOLDER [--agent NAME]
                                   allow an agent there. Add a folder again
                                   with another agent to have both
slc phone projects remove FOLDER [--agent NAME]
slc phone start ID [--branch NAME] [--json] < INSTRUCTION
                                   start the agent of a line of the list, by its
                                   id in --json. The page runs this. With
                                   --branch it gets a new worktree of its own";

fn run(args: &[OsString]) -> Result<()> {
    let mut options = words(args)?;
    if options.flag("--help") || options.flag("-h") || options.0.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let dir = state_dir()?;
    let json = options.flag("--json");
    let agent = options.take("--agent")?;
    let branch = options.take("--branch")?;
    let rest: Vec<_> = options.0.iter().map(String::as_str).collect();
    match (rest.as_slice(), &agent, &branch) {
        (["projects"], None, None) => {
            let all = phone::projects(&dir)?;
            if json {
                let rows = all.iter().map(|p| {
                    serde_json::json!({
                        "id": p.id(),
                        "project": place(&p.root),
                        "agent": p.agent,
                        "folder": p.root,
                    })
                });
                println!("{}", serde_json::Value::from_iter(rows));
                return Ok(());
            }
            if all.is_empty() {
                println!("None. Allow one with slc phone projects add FOLDER");
            }
            for (i, p) in all.iter().enumerate() {
                let root = clean(&p.root.to_string_lossy());
                println!("{}  {}  {root}", i + 1, p.agent);
            }
            Ok(())
        }
        (["projects", "add", folder], agent, None) if !json => {
            by_the_user()?;
            let project = phone::allow(&dir, folder, agent.as_deref())?;
            let root = clean(&project.root.to_string_lossy());
            println!("{} can be started in {root} from a phone.", project.agent);
            Ok(())
        }
        (["projects", "remove", folder], agent, None) if !json => {
            let root = phone::forbid(&dir, folder, agent.as_deref())?;
            println!(
                "{} is no longer allowed in {}.",
                agent.as_deref().unwrap_or("Every agent"),
                clean(&root.to_string_lossy())
            );
            Ok(())
        }
        (["start", id], None, branch) => {
            let all = phone::projects(&dir)?;
            let project = all.iter().find(|p| p.id() == *id);
            let project = project.context("that is no longer allowed. Look at the list again")?;
            let text = instruction(&read("-")?)?;
            let begun = match branch {
                Some(branch) => project.start_on(branch, &text),
                None => project.start(&text),
            };
            let begun = begun.map_err(|e| anyhow::anyhow!(clean(&format!("{e:#}"))))?;
            if json {
                let notes: Vec<_> = begun.notes.iter().map(|n| clean(n)).collect();
                let told = serde_json::json!({ "session": begun.session, "notes": notes });
                println!("{told}");
            } else {
                begun
                    .notes
                    .iter()
                    .for_each(|n| eprintln!("slc: {}", clean(n)));
                println!("#{}", begun.session);
            }
            Ok(())
        }
        _ => bail!("unexpected arguments, see slc phone --help"),
    }
}
