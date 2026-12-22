//! Review notes of the current worktree, so that an agent can read them and
//! mark them as resolved by itself.
use super::Command;
use crate::{
    notes::{
        Book, Note,
        message::message,
        store::{Op, apply, current},
    },
    sessions::{self, clean},
    tasks,
    typing::{To, deliver},
};
use anyhow::{Context, Error, Result, bail};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
};
use subline_terminal_proto as wire;

pub(super) const COMMAND: Command = Command {
    about: "List and send review notes",
    usage: "slc notes [list] [--all] [--json]
slc notes send [ID...] [--to SESSION] [--no-enter | --print]
slc notes resolve ID...
slc notes clear (ID... | --sent | --resolved | --all)",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "notes",
    run: |args| run(&args[1..]),
};

const HELP: &str = "
Work with the review notes of the worktree you are in.

  list      Open notes with their file, lines, code and text. --all adds the
            resolved ones. A note is outdated when its code is gone.
  send      Type notes into a session of this worktree, by default all open
            ones that were not sent yet. Enter submits them unless --no-enter
            is given. Text that is not submitted yet in the session is never
            submitted along. --print shows the exact text and sends nothing.
  resolve   Mark notes as dealt with.
  clear     Delete notes. What was written in them is lost.";

fn invalid() -> Error {
    Error::msg(format!(
        "Usage: {}",
        COMMAND.usage.replace('\n', "\n       ")
    ))
}

#[derive(Default)]
struct Options {
    ids: Vec<u64>,
    flags: Vec<String>,
    to: Option<String>,
}

impl Options {
    fn new(args: &[OsString], allowed: &[&str], ids: bool) -> Result<Self> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let arg = arg.to_str().ok_or_else(invalid)?;
            if arg == "--to" && allowed.contains(&arg) && options.to.is_none() {
                let name = args.next().and_then(|a| a.to_str()).ok_or_else(invalid)?;
                options.to = Some(name.into());
            } else if allowed.contains(&arg) && !options.has(arg) {
                options.flags.push(arg.into());
            } else if ids && let Ok(id) = arg.trim_start_matches('#').parse() {
                options.ids.push(id);
            } else {
                return Err(invalid());
            }
        }
        Ok(options)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    /// The notes given by ID. Each must exist.
    fn known(&self, book: &Book) -> Result<()> {
        for id in &self.ids {
            book.note(*id)
                .with_context(|| format!("No note #{id} here"))?;
        }
        Ok(())
    }
}

fn run(args: &[OsString]) -> Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}\n{HELP}", invalid());
        return Ok(());
    }
    let (command, rest) = match args.first().and_then(|a| a.to_str()) {
        None => ("list", args),
        Some(flag) if flag.starts_with('-') => ("list", args),
        Some(word) => (word, &args[1..]),
    };
    let options = match command {
        "list" => Options::new(rest, &["--all", "--json"], false)?,
        "send" => Options::new(rest, &["--to", "--no-enter", "--print"], true)?,
        "resolve" => Options::new(rest, &[], true)?,
        "clear" => Options::new(rest, &["--sent", "--resolved", "--all"], true)?,
        _ => return Err(invalid()),
    };
    let (active, trees) = super::discover(Path::new("."))?;
    let root = trees[active].root.clone();
    let state = tasks::state_dir()?;
    let book = current(&state, &root).map_err(Error::msg)?;
    options.known(&book)?;
    let save = |op| apply(&state, &root, op).map(drop).map_err(Error::msg);
    match command {
        "list" => list(&book, &options),
        "resolve" => {
            if options.ids.is_empty() {
                return Err(invalid());
            }
            save(Op::Resolve(options.ids, true))
        }
        "clear" => {
            let ids: Vec<_> = book
                .notes
                .iter()
                .filter(|n| {
                    options.has("--all")
                        || options.has("--sent") && n.sent.is_some()
                        || options.has("--resolved") && n.resolved
                        || options.ids.contains(&n.id)
                })
                .map(|n| n.id)
                .collect();
            if options.ids.is_empty() && options.flags.is_empty() {
                let count = |keep: fn(&&Note) -> bool| book.notes.iter().filter(keep).count();
                bail!(
                    "This deletes what was written. Name the notes by ID, or give --sent ({}), --resolved ({}) or --all ({}).",
                    count(|n| n.sent.is_some()),
                    count(|n| n.resolved),
                    count(|_| true)
                );
            }
            save(Op::Remove(ids.clone()))?;
            println!("Deleted {} of {} notes", ids.len(), book.notes.len());
            Ok(())
        }
        _ => {
            let chosen: Vec<_> = book
                .notes
                .iter()
                .filter(|n| match options.ids.is_empty() {
                    true => !n.resolved && n.sent.is_none(),
                    false => options.ids.contains(&n.id),
                })
                .collect();
            if chosen.is_empty() {
                bail!("No open notes that were not sent yet. Name the notes to send by ID.");
            }
            let sent = chosen.iter().map(|n| (n.id, n.text.clone())).collect();
            let text = message(chosen);
            if options.has("--print") {
                println!("{text}");
                return Ok(());
            }
            let roots: Vec<_> = trees.iter().map(|t| t.root.clone()).collect();
            let to = target(&roots, active, options.to.as_deref(), &book)?;
            let enter = !options.has("--no-enter");
            let name = deliver(&to, &text, enter).map_err(Error::msg)?;
            save(Op::Sent(sent, name.clone()))?;
            println!("Sent to {name}");
            Ok(())
        }
    }
}

fn list(book: &Book, options: &Options) -> Result<()> {
    let notes = book.notes.iter();
    let notes: Vec<_> = notes
        .filter(|n| !n.resolved || options.has("--all"))
        .collect();
    let mut out = io::stdout().lock();
    if options.has("--json") {
        let rows: Vec<_> = notes
            .iter()
            .map(|n| {
                serde_json::json!({
                    "id": n.id,
                    "path": n.path.to_string_lossy(),
                    "side": n.side,
                    "line": n.line,
                    "end": n.line + (n.code.len() as u32).saturating_sub(1),
                    "code": n.code,
                    "text": n.text,
                    "created": n.created,
                    "sent": n.sent,
                    "resolved": n.resolved,
                    "outdated": n.outdated,
                })
            })
            .collect();
        writeln!(out, "{}", serde_json::Value::Array(rows))?;
        return Ok(());
    }
    if notes.is_empty() {
        writeln!(out, "No open notes")?;
    }
    for note in notes {
        writeln!(out, "#{}  {}", note.id, note.state())?;
        // The first line of a message is its heading.
        let text = message([note]);
        let body = text.split_once("\n\n").map_or(&*text, |(_, body)| body);
        writeln!(out, "{body}\n")?;
    }
    Ok(())
}

/// The session to send to: the named one, or the only agent of the worktree,
/// or the one that got notes before.
fn target(roots: &[PathBuf], active: usize, name: Option<&str>, book: &Book) -> Result<To> {
    let mut socket = sessions::connect()?;
    let mut list = sessions::list(&mut socket)?;
    let own = wire::env::own_session();
    if let Some(name) = name {
        let by_id = name
            .trim_start_matches('#')
            .parse()
            .ok()
            .map(wire::SessionId);
        let found = list
            .iter()
            .find(|s| s.name == name)
            .or_else(|| list.iter().find(|s| Some(s.id) == by_id));
        let found = found.with_context(|| format!("No live session {}", clean(name)))?;
        if Some(found.id) == own {
            bail!("This is the session the command runs in. Read the notes with slc notes list.");
        }
        return Ok(To::new(&socket, found));
    }
    sessions::exclude_workers(&mut list, &mut Default::default());
    list.retain(|s| {
        let dir = s.dir.as_ref().or(s.cwd.as_ref()).map(Path::new);
        let owner = dir.and_then(|dir| {
            let owners = roots.iter().enumerate().filter(|(_, r)| dir.starts_with(r));
            owners.max_by_key(|(_, r)| r.components().count())
        });
        owner.is_some_and(|(i, _)| i == active)
            && s.ended.is_none()
            && Some(s.id) != own
            && sessions::agent_program(s).is_some()
    });
    let last = book.notes.iter().filter_map(|n| n.sent.as_ref());
    let last = last.max_by_key(|s| s.at).map(|s| &*s.session);
    let used = list
        .iter()
        .find(|s| Some(&*sessions::display_name(s)) == last);
    match (&list[..], used) {
        ([one], _) => Ok(To::new(&socket, one)),
        (_, Some(used)) => Ok(To::new(&socket, used)),
        ([], _) => bail!("No agent session in this worktree. Name a session with --to."),
        (several, _) => {
            let names: Vec<_> = several.iter().map(|s| clean(&s.name)).collect();
            bail!(
                "Several agents work here. Choose with --to: {}",
                names.join(", ")
            )
        }
    }
}
