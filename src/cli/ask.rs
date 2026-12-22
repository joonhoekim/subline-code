//! `slc ask`: put a decision to the user. A worker's question goes to its lead.
use super::{Command, cut_off, words};
use crate::{
    decisions::{
        Question, Questions,
        body::lines,
        questions::{Asker, Draft, State},
    },
    ports::Process,
    sessions::{agent_program, clean},
    tasks::{Options, Whose, here, is_worker, own_place, state_dir},
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};
use subline_core::Store;

pub(super) const COMMAND: Command = Command {
    about: "Put a question to the user",
    usage: "slc ask QUESTION [--option TEXT]... [--recommend N] [--later]
slc ask wait ID [--timeout SECONDS]
slc ask list [--json]
slc ask withdraw ID",
    notes: "",
    own_help: true,
    // The task commands have the one of a worker.
    claims: |args| args[0] == "ask" && !is_worker(),
    run: |args| run(&args[1..]),
};

const HELP: &str = "Usage: slc ask QUESTION [--option TEXT]... [--recommend N] [--later]
                        [--timeout SECONDS] [--request KEY]
       slc ask wait ID [--timeout SECONDS]
       slc ask list [--json]
       slc ask withdraw ID

Ask the user something only they can decide. The question shows as a card in
the workbench at this worktree. The user picks one of up to 9 options, writes
an answer or declines. --recommend marks the option you would take, from 1.

The command prints the question's ID, such as D1, and waits for the answer.
After --timeout (540 seconds) it ends without one, and the question stays. Go on
with slc ask wait D1. --later does not wait at all. When the answer comes while
the agent in this session rests, slc types one line that names the command to
read it.

A question that no longer matters is taken back with withdraw. With --request a
repeated command finds the same question again.";

const TIMEOUT: u64 = 540;

fn run(args: &[OsString]) -> Result<()> {
    let mut options = words(args)?;
    if options.flag("--help") || options.flag("-h") || options.0.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let dir = state_dir()?;
    let store = Questions::at(&dir);
    match options.0[0].as_str() {
        "list" => {
            let json = options.flag("--json");
            one(&options, 1)?;
            list(&store, json)
        }
        "withdraw" => {
            one(&options, 2)?;
            let id = number(&options.0[1])?;
            store.withdraw(id)?;
            println!("D{id}  withdrawn");
            Ok(())
        }
        "wait" => {
            let timeout = timeout(&mut options)?;
            one(&options, 2)?;
            wait(&store, number(&options.0[1])?, timeout)
        }
        _ => {
            // An agent may have dropped the variables that make this a
            // worker's shell.
            let db = Store::reader(&dir)?;
            if let Some(Whose::Worker(_)) = here(db.as_ref())? {
                return Err(cut_off("ask 'QUESTION'"));
            }
            ask(&store, options)
        }
    }
}

fn one(options: &Options, count: usize) -> Result<()> {
    let plain = !options.0.iter().any(|w| w.starts_with("--"));
    ensure!(
        options.0.len() == count && plain,
        "unexpected arguments, see slc ask --help"
    );
    Ok(())
}

fn number(id: &str) -> Result<u64> {
    let digits = id.strip_prefix('D').unwrap_or(id);
    digits.parse().context("expected an ID such as D1")
}

fn timeout(options: &mut Options) -> Result<Duration> {
    let seconds = options.take("--timeout")?.map(|s| s.parse()).transpose();
    let seconds = seconds.context("expected a number of seconds")?;
    // More than a clock can add would end the command.
    const YEAR: u64 = 365 * 24 * 3600;
    Ok(Duration::from_secs(seconds.unwrap_or(TIMEOUT).min(YEAR)))
}

fn ask(store: &Questions, mut options: Options) -> Result<()> {
    let later = options.flag("--later");
    let timeout = timeout(&mut options)?;
    let key = options.take("--request")?;
    let recommend = options.take("--recommend")?;
    let mut choices = vec![];
    while let Some(at) = options.0.iter().position(|w| w == "--option") {
        ensure!(at + 1 < options.0.len(), "--option needs a text");
        choices.push(options.0.remove(at + 1));
        options.0.remove(at);
    }
    one(&options, 1)?;
    let recommended = recommend
        .map(|n| {
            let n: usize = n
                .parse()
                .context("--recommend takes the number of an option")?;
            ensure!(
                (1..=choices.len()).contains(&n),
                "--recommend names no option"
            );
            Ok(n - 1)
        })
        .transpose()?;
    let root = std::env::current_dir()?;
    let asker = own_place().map(|(place, info)| Asker {
        daemon: place.daemon,
        session: place.session,
        process: place.process,
        name: info.name.clone(),
        program: agent_program(&info).map(|p| p.to_string()),
    });
    let id = store.ask(Draft {
        root: root.canonicalize().unwrap_or(root),
        text: options.0.remove(0),
        options: choices,
        recommended,
        asker,
        key,
    })?;
    if later {
        println!("D{id}  asked. Read the answer with slc ask wait D{id}");
        return Ok(());
    }
    println!("D{id}  waits for the user");
    io::stdout().flush()?;
    wait(store, id, timeout)
}

/// Print the answer once it is there. While this process lives, no line is
/// typed into its session.
fn wait(store: &Questions, id: u64, timeout: Duration) -> Result<()> {
    let own = Process::read(std::process::id()).and_then(Process::identity);
    let mut q = store.wait(id, own)?;
    let end = Instant::now() + timeout;
    let mut stamp = store.stamp();
    while q.open() {
        if Instant::now() >= end {
            store.wait(id, None)?;
            println!("D{id}  no answer yet. Continue with slc ask wait D{id}");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(300).min(timeout));
        let now = store.stamp();
        if now != stamp {
            stamp = now;
            q = store.read()?.get(id)?.clone();
        }
    }
    show(&q)?;
    io::stdout().flush()?;
    store.mark_read(id)
}

fn show(q: &Question) -> Result<()> {
    let mut out = io::stdout().lock();
    match &q.state {
        State::Open => writeln!(out, "D{}  waits", q.id)?,
        State::Withdrawn => writeln!(out, "D{}  withdrawn", q.id)?,
        State::Answered(answer) => {
            writeln!(out, "D{}  answered", q.id)?;
            for line in lines(answer) {
                writeln!(out, "{line}")?;
            }
        }
        State::Declined(why) => writeln!(
            out,
            "D{}  the user does not answer this. {}",
            q.id,
            clean(why)
        )?,
    }
    Ok(())
}

fn list(store: &Questions, json: bool) -> Result<()> {
    let shelf = store.read()?;
    let mut out = io::stdout().lock();
    if json {
        let rows = shelf.questions.iter().map(|q| {
            let (state, answer) = match &q.state {
                State::Open => ("open", None),
                State::Answered(a) => ("answered", Some(a)),
                State::Declined(a) => ("declined", Some(a)),
                State::Withdrawn => ("withdrawn", None),
            };
            serde_json::json!({
                "id": q.id, "state": state, "text": q.text, "options": q.options,
                "recommended": q.recommended.map(|i| i + 1), "answer": answer,
                "worktree": q.root.to_string_lossy(), "asked_ms": q.asked_ms, "read": !q.unread(),
            })
        });
        writeln!(out, "{}", serde_json::Value::Array(rows.collect()))?;
        return Ok(());
    }
    for q in shelf.questions.iter().filter(|q| q.open() || q.unread()) {
        let state = if q.open() {
            "waits"
        } else {
            "answered, not read"
        };
        let text = crate::tasks::short(&q.text, 80);
        writeln!(
            out,
            "D{}  {state}  {text}\n  {}",
            q.id,
            clean(&q.root.to_string_lossy())
        )?;
    }
    Ok(())
}
