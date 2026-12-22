//! Commands of a session bound to an assignment.
use crate::{
    launch, notify,
    sessions::clean,
    tasks::{
        Binding, Options, bridge, brief, browser, card, dispatch, handoff, id, print_card, tell,
        wake,
    },
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use subline_core::{Assignment, Store};
use subline_terminal_proto as wire;

/// Each command with the number of words it needs before its options.
pub(super) const COMMANDS: &[(&str, usize)] = &[
    ("context", 0),
    ("ask", 1),
    ("wait", 1),
    ("ack", 1),
    ("instructions", 0),
    ("notify", 1),
    ("finish", 1),
    ("browser", 1),
    ("delegate", 1),
    ("children", 0),
];

pub(super) fn handles(name: &str) -> bool {
    COMMANDS.iter().any(|(command, _)| *command == name)
}

pub(super) struct Call<'a> {
    pub op: &'a str,
    pub words: &'a [String],
    pub options: Options,
    /// The program after `--`.
    pub command: &'a [String],
    pub key: String,
    /// The launcher's connection, when the program runs outside the session.
    pub via: Option<&'a str>,
}

pub(super) fn run(db: &mut Store, dir: &Path, binding: Binding, call: Call) -> Result<()> {
    let Call {
        op,
        words: pos,
        mut options,
        command,
        key,
        via,
    } = call;
    let m = binding.worker();
    if let Some(requested) = options.take("--run")? {
        ensure!(id(&requested, 'R')? == m.run, "wrong run for this session")
    }
    match op {
        "context" => {
            options.done()?;
            let t = db.context(&m)?;
            let prefix = match via {
                Some(path) => bridge::prefix(Path::new(path))?,
                None => "\"$SUBLINE_CODE_BIN\"".to_owned(),
            };
            println!("{}", brief(&t, m.run, &prefix, binding.local_only));
            handoff(db, &t)?;
            // Only what this card shows. One that arrives meanwhile stays unread.
            let current = t.runs.iter().find(|r| r.id == m.run);
            let shown = current.map_or_else(Vec::new, |r| r.messages.clone());
            print_card(card(t, false, dir));
            std::io::stdout().flush()?;
            db.read(&m, &shown)?;
        }
        "instructions" => {
            options.done()?;
            if tell::deliver(db, &m, &mut std::io::stdout().lock())? == 0 {
                println!("No unread instructions.");
            }
        }
        "delegate" => {
            let parent = db.context(&m)?;
            let owner = options.take("--owner")?.unwrap_or_else(|| "worker".into());
            let files = options.take("--files")?.unwrap_or(parent.files);
            let expected = options.take("--expect")?.unwrap_or(parent.expected);
            options.done()?;
            let session = wire::SessionId(binding.session.parse()?);
            let (task, claim) = db.delegate(
                &m,
                Assignment {
                    root: &parent.root,
                    goal: &pos[1],
                    owner: &owner,
                    files: &files,
                    expected: &expected,
                },
                command,
                &key,
            )?;
            let caller = Some(launch::Parent {
                daemon: &binding.daemon,
                session,
                local_only: binding.local_only,
            });
            dispatch(db, dir, &parent.root, task, &claim, command, caller)
            .with_context(|| {
                format!("T{task} R{} delegation failed. Check children and ask the lead before retrying", claim.id)
            })?;
            println!("T{task} R{}", claim.id);
        }
        "children" => {
            let timeout = options
                .take("--timeout")?
                .unwrap_or_else(|| "0".into())
                .parse()?;
            options.done()?;
            let start = Instant::now();
            loop {
                let (remaining, children) = db.children(&m)?;
                if start.elapsed() >= Duration::from_secs(timeout)
                    || children.iter().all(|c| c.state == "closed")
                    || children.iter().any(|c| c.state == "stopped")
                {
                    println!("Remaining worker slots  {remaining}");
                    for child in children {
                        println!(
                            "T{}  R{}  {}  {}",
                            child.task,
                            child.run,
                            child.state,
                            clean(&child.goal)
                        );
                        if let (Some(result), Some(evidence)) = (child.result, child.evidence) {
                            println!(
                                "  Result  {}\n  Evidence  {}",
                                clean(&result),
                                clean(&evidence)
                            );
                        }
                    }
                    break;
                }
                thread::sleep(Duration::from_millis(300));
            }
        }
        "notify" => {
            let title = options.take("--title")?;
            options.done()?;
            let text = notify::text(&pos[1])?;
            if db.may_notify(m.run)? {
                let task = db.context(&m)?;
                let title =
                    notify::title(&task.root, Some((task.id, &task.goal)), title.as_deref());
                notify::report(notify::push(Some(binding.daemon.clone()), title, text)?)?;
            } else {
                let text = match title {
                    Some(title) => format!("{}: {text}", clean(&title)),
                    None => text,
                };
                println!("N{} to the lead", db.notice(&m, &text, &key)?);
            }
        }
        "ask" => {
            options.done()?;
            println!("Q{}", db.ask(&m, &pos[1], &key)?)
        }
        "wait" => {
            let timeout: u64 = options
                .take("--timeout")?
                .unwrap_or_else(|| "60".into())
                .parse()?;
            options.done()?;
            let start = Instant::now();
            let q = id(&pos[1], 'Q')?;
            loop {
                // Apart from the answer, which a script may capture.
                tell::deliver(db, &m, &mut std::io::stderr().lock())?;
                if let Some(answer) = db.receive(&m, q)? {
                    let mut out = std::io::stdout().lock();
                    writeln!(out, "{answer}")?;
                    out.flush()?;
                    db.delivered(&m, q)?;
                    break;
                }
                ensure!(
                    start.elapsed() < Duration::from_secs(timeout),
                    "no reply yet. Run wait Q{q} again"
                );
                thread::sleep(Duration::from_millis(300))
            }
        }
        "ack" => {
            options.done()?;
            println!("Q{}", db.ack(&m, id(&pos[1], 'Q')?, &key)?)
        }
        "finish" => {
            let evidence = options.take("--evidence")?.context("missing --evidence")?;
            let preview = options.take("--preview")?;
            let tab = options.flag("--tab");
            options.done()?;
            ensure!(!tab || preview.is_none(), "choose --preview or --tab");
            if binding.local_only
                && let Some(url) = &preview
            {
                subline_core::browser_origin(url, true)?;
            }
            let run = if tab {
                browser::finish(db, &m, &pos[1], &evidence, &key)?
            } else {
                db.finish_with_preview(&m, &pos[1], &evidence, preview.as_deref(), &key)?
            };
            println!("R{run}")
        }
        _ => bail!("unknown worker command"),
    }
    if matches!(op, "ask" | "ack" | "wait" | "finish") {
        let _ = binding.publish(db);
    }
    if matches!(op, "ask" | "notify" | "finish") {
        wake::kick(db, dir, m.run);
    }
    if !matches!(op, "context" | "instructions" | "wait") {
        tell::remind(db, &m);
    }
    Ok(())
}
