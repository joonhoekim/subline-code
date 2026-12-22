//! Automations: agents and programs that start at set times.
use super::{
    Command, terminal,
    worktree::{one_line, read_text as read, value},
};
use crate::{
    agents::options::NEVER,
    automation::{
        Changes, Definition, Overlap, Program, SERVICE, Store,
        page::skips,
        runner::{self, Claim},
        runs::Run,
        schedule, scheduler, supervise,
    },
    project_settings::Stores,
    service::Service,
    sessions::clean,
};
use anyhow::{Context, Result, bail, ensure};
use jiff::Timestamp;
use serde_json::{Value as Json, json};
use std::{ffi::OsString, path::Path};
use toml_edit::{Array, Value};
use unicode_width::UnicodeWidthStr;

pub(super) const COMMAND: Command = Command {
    usage: "slc auto list [--json]
slc auto add NAME SCHEDULE [OPTIONS] (--agent NAME --prompt TEXT | -- PROGRAM ARGS)
slc auto edit NAME [SCHEDULE] [OPTIONS]
slc auto show NAME [--json]
slc auto enable|disable|remove NAME
slc auto run|runs NAME [--json]
slc auto logs|stop NAME [RUN]
slc auto service install|uninstall|status
slc auto tick|serve",
    notes: "auto starts an agent or a program at set times. See auto --help.",
    own_help: true,
    claims: |args| args[0] == "auto" || args[0] == "__auto",
    run,
};

const HELP: &str =
    "Usage: slc auto add NAME SCHEDULE [OPTIONS] (--agent NAME --prompt TEXT | -- PROGRAM ARGS)
       slc auto edit NAME [SCHEDULE] [OPTIONS]
       slc auto list | show NAME [--json]
       slc auto enable | disable | remove NAME
       slc auto run NAME              start a run now, in a session
       slc auto runs [NAME]           past runs and their results
       slc auto logs NAME [RUN]       what a run printed, by default the last
       slc auto stop NAME [RUN]       end a run and its session

       slc auto service install       start automations on time, with a timer of
                                      yours in systemd or launchd. It shows what
                                      it writes and asks. --dry-run only shows,
                                      --yes does not ask
       slc auto service uninstall     remove the timer again
       slc auto service status        whether anything starts them
       slc auto serve                 start them from this terminal instead
       slc auto tick                  start what is due now. The timer calls it

Schedule, one of
  --cron 'M H D M W'     minute, hour, day, month and weekday, such as
                         '30 7 * * mon-fri', or @hourly, @daily, @weekly
  --every TIME           minutes or hours apart, such as 30m or 6h
  --at 'DATE TIME'       once, such as '2030-01-31 09:00'
  --timezone NAME        for --cron and --at, such as Europe/Berlin. The
                         computer's own by default, also written as local

What runs
  --agent NAME           claude, codex, gemini or opencode
  --prompt TEXT          the agent's instruction
  --prompt-file FILE     read it from a file, or - for stdin
  -- PROGRAM ARGS        any other program

Where
  --folder FOLDER        a project or worktree, by default the current one
  --new-worktree         a new worktree for each run, with the project's
                         settings. --same-folder turns it off again
  --base REF             start those worktrees here

When it does not run
  --check COMMAND        a shell command that succeeds when a run is needed.
                         '' removes it
  --overlap WAY          when the last run is still going: skip this one (the
                         default), parallel, or replace the last one
  --max-parallel COUNT   the most runs at once with parallel, by default 4
  --limit TIME           end a run after this time, by default 2h
  --late TIME            make up for a missed run, once, if it is less late
                         than this. By default 1h

run leaves out the check. A run ends when its program ends, or when the agent
says that its turn is over. The agent's session then stays open until the next
run, and longer if you looked at it. An agent that says nothing runs until the
limit.

edit without options opens the file in $VISUAL or $EDITOR. add takes
--disabled to leave the automation off. Every command that prints takes
--json. Times are shown on this computer's clock.

When the clocks change, a time that is skipped runs as soon as the change is
over, and a time that comes twice runs at the first. A schedule for every
hour goes by elapsed time.";

fn run(args: &[OsString]) -> Result<()> {
    if let [word, name, id] = args
        && word == "__auto"
    {
        let id = id.to_str().and_then(|id| id.parse().ok());
        let (name, id) = name.to_str().zip(id).context("Unexpected arguments")?;
        return supervise::run(name, id).map_err(one_line);
    }
    let options = args.iter().take_while(|a| *a != "--");
    if args.len() == 1 || options.into_iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let op = args[1].to_str().unwrap_or_default();
    let rest = &args[2..];
    let store = Store::user().map_err(one_line)?;
    match op {
        "add" => add(&store, rest),
        "edit" => edit(&store, rest),
        "list" => list(&store, rest),
        "show" => show(&store, rest),
        "enable" => switch(&store, rest, true),
        "disable" => switch(&store, rest, false),
        "remove" => remove(&store, rest),
        "run" => start(&store, rest),
        "runs" => runs(&store, rest),
        "logs" => logs(&store, rest),
        "stop" => stop(&store, rest),
        "service" => service(&store, rest),
        "tick" | "serve" => {
            ensure!(rest.is_empty(), "{op} takes no options");
            if op == "serve" {
                return scheduler::serve(&store).map_err(one_line);
            }
            scheduler::tick(&store);
            Ok(())
        }
        _ => bail!("Unexpected {op:?}. See slc auto --help"),
    }
}

/// Names and `--json`, for the commands that take nothing else.
fn words(args: &[OsString]) -> Result<(Vec<&str>, bool)> {
    let mut json = false;
    let mut names = vec![];
    for arg in args {
        match arg.to_str().unwrap_or_default() {
            "--json" => json = true,
            word if !word.is_empty() && !word.starts_with('-') => names.push(word),
            _ => bail!(
                "Unexpected {:?}. See slc auto --help",
                arg.to_string_lossy()
            ),
        }
    }
    Ok((names, json))
}

fn one(args: &[OsString]) -> Result<(&str, bool)> {
    match words(args)? {
        (names, json) if names.len() == 1 => Ok((names[0], json)),
        _ => bail!("Name one automation. See slc auto list"),
    }
}

fn details(store: &Store, d: &Definition, now: Timestamp) -> Json {
    let mut json = d.json(&store.path(&d.name));
    json["next_run"] = json!(store.next(d, now).map(schedule::stamp));
    json["last_run"] = match last(store, &d.name) {
        Ok(Some(run)) => run_json(store, &d.name, &run),
        Ok(None) => Json::Null,
        Err(e) => {
            json["problem"] = e.into();
            Json::Null
        }
    };
    json
}

fn last(store: &Store, name: &str) -> Result<Option<Run>, String> {
    Ok(store.runs(name)?.pop())
}

fn last_text(store: &Store, name: &str) -> String {
    match last(store, name) {
        Ok(Some(run)) => run.text(),
        Ok(None) => "none".into(),
        Err(e) => clean(&e),
    }
}

fn run_json(store: &Store, name: &str, run: &Run) -> Json {
    let stamp = |at: Option<i64>| at.map(|at| schedule::stamp(schedule::second(at)));
    json!({
        "automation": name,
        "run": run.id,
        "result": run.outcome,
        "note": run.note,
        "exit_code": run.code,
        "due": stamp(run.due),
        "start": stamp(Some(run.start)),
        "end": stamp(run.end),
        "session": store.session(name, run),
        "folder": run.folder,
        "conversation": run.conversation,
        "resume": run.resume,
    })
}

fn run_text(store: &Store, name: &str, run: &Run) -> String {
    let mut parts = vec![
        format!("{:>4}", run.id),
        schedule::show(schedule::second(run.start)),
        format!("{:11}", run.outcome.word()),
        run.took(Timestamp::now()),
    ];
    if let Some(session) = store.session(name, run) {
        parts.push(format!("session #{session}"));
    }
    parts.push(clean(&run.note));
    parts.extend(run.resume.as_deref().map(clean));
    parts.retain(|p| !p.is_empty());
    parts.join("  ")
}

/// By display width, because a name can have wide characters.
fn pad(name: &str, width: usize) -> String {
    format!("{name}{}", " ".repeat(width.saturating_sub(name.width())))
}

fn print(json: &Json) {
    println!("{json:#}");
}

fn list(store: &Store, args: &[OsString]) -> Result<()> {
    let (names, json) = words(args)?;
    ensure!(names.is_empty(), "list takes no name. Use slc auto show");
    let now = Timestamp::now();
    let all = store.list().map_err(one_line)?;
    if json {
        let rows = all.iter().map(|(name, loaded)| match loaded {
            Ok(d) => details(store, d, now),
            Err(e) => json!({"name": name, "problem": e}),
        });
        print(&Json::Array(rows.collect()));
        return Ok(());
    }
    if all.is_empty() {
        eprintln!("No automations. Add one with slc auto add. See slc auto --help");
    }
    let width = all.iter().map(|(n, _)| n.width()).max().unwrap_or(0);
    let any = all.iter().any(|(_, d)| d.as_ref().is_ok_and(|d| d.enabled));
    for (name, loaded) in all {
        match loaded {
            Ok(d) => println!(
                "{}  {:3}  next {}  ·  last {}  ·  {}  ·  {}",
                pad(&name, width),
                if d.enabled { "on" } else { "off" },
                store.next_text(&d, now),
                last_text(store, &name),
                d.schedule.key(),
                clean(&d.summary())
            ),
            Err(e) => println!("{}  !    {}", pad(&name, width), clean(&e)),
        }
    }
    if any {
        hint(store);
    }
    Ok(())
}

fn show(store: &Store, args: &[OsString]) -> Result<()> {
    let (name, json) = one(args)?;
    let d = store.load(name).map_err(one_line)?;
    let now = Timestamp::now();
    if json {
        print(&details(store, &d, now));
        return Ok(());
    }
    let row = |label: &str, text: &str| println!("  {label:9}  {}", clean(text));
    println!("{name}  ·  {}", if d.enabled { "on" } else { "off" });
    row("Folder", &d.folder.to_string_lossy());
    if d.fresh {
        let base = d.base.as_deref().unwrap_or("the project's base");
        row("Worktree", &format!("new for each run, from {base}"));
    }
    match &d.program {
        Program::Agent(agent) => {
            row("Agent", agent);
            if skips(&d, &Stores::user(), &mut Default::default()) {
                row("", NEVER);
            }
            for (i, line) in d.prompt.trim().lines().enumerate() {
                row(if i == 0 { "Prompt" } else { "" }, line);
            }
        }
        Program::Command(words) => row("Command", &words.join(" ")),
    }
    row("Schedule", &d.schedule.key());
    row("Next", &store.next_text(&d, now));
    row("Last", &last_text(store, name));
    if let Some(check) = &d.check {
        row("Check", check);
    }
    row("Overlap", d.overlap.word());
    if d.overlap == Overlap::Parallel {
        row("At most", &format!("{} at once", d.most));
    }
    row("Limit", &schedule::length(d.limit));
    row("Late", &schedule::length(d.late));
    row("File", &store.path(name).to_string_lossy());
    Ok(())
}

#[derive(Default)]
struct Options {
    changes: Changes,
    json: bool,
    folder: bool,
}

/// The part of a project or worktree a folder belongs to.
fn folder(path: &Path) -> Result<Value> {
    let named = || path.to_string_lossy().into_owned();
    let (i, mut trees) = super::discover(path).with_context(named)?;
    let root = trees.swap_remove(i).root;
    let root = root
        .to_str()
        .context("Expected a folder with a UTF-8 path")?;
    Ok(root.into())
}

fn options(args: &[OsString]) -> Result<Options> {
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let (before, command) = args.split_at(end);
    let mut found = Options::default();
    let mut set = |key, value: Option<Value>| {
        // The last of two equal options counts, as elsewhere.
        found.changes.retain(|(k, _)| *k != key);
        found.changes.push((key, value));
    };
    let schedule = |set: &mut dyn FnMut(&'static str, Option<Value>), key, text: &str| {
        for other in ["cron", "every", "at"] {
            set(other, (other == key).then(|| text.into()));
        }
    };
    let mut json = false;
    let mut chosen = false;
    let mut prompt = false;
    let mut schedules = 0;
    let mut args = before.iter();
    while let Some(arg) = args.next() {
        let name = arg.to_str().unwrap_or_default();
        match name {
            "--json" => json = true,
            "--cron" | "--every" | "--at" => {
                schedules += 1;
                ensure!(schedules == 1, "Give one schedule");
                let key = match name {
                    "--cron" => "cron",
                    "--every" => "every",
                    _ => "at",
                };
                schedule(&mut set, key, value(name, &mut args)?);
            }
            "--timezone" => {
                let zone = value(name, &mut args)?;
                set("timezone", (zone != "local").then(|| zone.into()));
            }
            "--agent" => {
                ensure!(command.is_empty(), "Choose either --agent or -- PROGRAM");
                set("agent", Some(value(name, &mut args)?.into()));
                set("command", None);
            }
            "--prompt" | "--prompt-file" => {
                ensure!(!prompt, "Give one instruction");
                ensure!(command.is_empty(), "--prompt goes with --agent");
                prompt = true;
                let given = value(name, &mut args)?;
                let text = match name {
                    "--prompt" => given.to_owned(),
                    _ => read(given)?,
                };
                set("prompt", Some(text.into()));
            }
            "--folder" => {
                chosen = true;
                let path = args.next().context("--folder needs a folder")?;
                set("folder", Some(folder(Path::new(path))?));
            }
            "--new-worktree" => set("worktree", Some("new".into())),
            "--same-folder" => {
                set("worktree", None);
                set("base", None);
            }
            "--base" => set("base", Some(value(name, &mut args)?.into())),
            "--check" => {
                let text = args.next().and_then(|s| s.to_str());
                let text = text.context("--check needs a command")?;
                set("check", (!text.trim().is_empty()).then(|| text.into()));
            }
            "--overlap" => set("overlap", Some(value(name, &mut args)?.into())),
            "--max-parallel" => {
                let count = value(name, &mut args)?.parse::<i64>();
                let count = count.context("--max-parallel needs a whole number")?;
                set("max_parallel", Some(count.into()));
            }
            "--limit" => set("limit", Some(value(name, &mut args)?.into())),
            "--late" => set("late", Some(value(name, &mut args)?.into())),
            "--disabled" => set("enabled", Some(false.into())),
            _ => bail!(
                "Unexpected {:?}. See slc auto --help",
                arg.to_string_lossy()
            ),
        }
    }
    if let [_, words @ ..] = command {
        ensure!(!words.is_empty(), "Name a program after --");
        let words = words.iter().map(|w| w.to_str());
        let words: Option<Array> = words.collect::<Option<Vec<_>>>().map(Array::from_iter);
        let words = words.context("Expected UTF-8 program arguments")?;
        set("command", Some(words.into()));
        set("agent", None);
        set("prompt", None);
    }
    found.json = json;
    found.folder = chosen;
    Ok(found)
}

fn named(args: &[OsString]) -> Result<(&str, &[OsString])> {
    let (name, rest) = args.split_first().context("Name the automation")?;
    let name = name.to_str().filter(|n| !n.starts_with('-'));
    Ok((name.context("Name the automation first")?, rest))
}

/// What this command changed, for a person or a program.
fn report(store: &Store, d: &Definition, json: bool) {
    let now = Timestamp::now();
    if json {
        print(&details(store, d, now));
    } else {
        println!("{}  ·  next {}", d.name, store.next_text(d, now));
        if d.enabled {
            hint(store);
        }
    }
}

/// A schedule that never comes is a mistake, but one that is over is not.
fn check(d: &Definition, now: Timestamp) -> Result<()> {
    if d.fresh {
        let tree = super::discover(&d.folder).map(|(i, trees)| trees[i].git);
        ensure!(
            tree.unwrap_or(false),
            "A new worktree for each run needs a Git repository"
        );
    }
    ensure!(
        d.schedule.next(now, now).is_some(),
        "This schedule has no time left to run: {}",
        d.schedule.key()
    );
    Ok(())
}

/// Look at the result before it is written. The last writer wins, as with
/// any other editor of the file.
fn add(store: &Store, args: &[OsString]) -> Result<()> {
    let (name, rest) = named(args)?;
    let mut options = options(rest)?;
    if !options.folder {
        options
            .changes
            .push(("folder", Some(folder(Path::new("."))?)));
    }
    let now = Timestamp::now();
    let d = store.create(name, options.changes, &|d| {
        check(d, now).map_err(|e| e.to_string())
    });
    let d = d.map_err(one_line)?;
    store.restart(&d, now).map_err(one_line)?;
    report(store, &d, options.json);
    Ok(())
}

fn edit(store: &Store, args: &[OsString]) -> Result<()> {
    let (name, rest) = named(args)?;
    let options = options(rest)?;
    let old = store.load(name);
    if options.changes.is_empty() {
        ensure!(!options.json, "Name what to change. See slc auto --help");
        return by_hand(store, name);
    }
    let now = Timestamp::now();
    let new_times = |key: &str| matches!(key, "cron" | "every" | "at" | "timezone" | "worktree");
    let checks = options.changes.iter().any(|(k, _)| new_times(k));
    let d = store.change(name, options.changes, &|d| match checks {
        true => check(d, now).map_err(|e| e.to_string()),
        false => Ok(()),
    });
    let d = d.map_err(one_line)?;
    if old.is_ok_and(|old| old.schedule != d.schedule || old.enabled != d.enabled) {
        store.restart(&d, now).map_err(one_line)?;
    }
    report(store, &d, options.json);
    Ok(())
}

fn by_hand(store: &Store, name: &str) -> Result<()> {
    ensure!(
        terminal::present(),
        "Name what to change, or run this in a terminal. See slc auto --help"
    );
    let path = store.path(name);
    ensure!(
        path.exists(),
        "No automation named {name:?}. See slc auto list"
    );
    let status = std::process::Command::new("sh")
        .args(["-c", "exec ${VISUAL:-${EDITOR:-vi}} \"$1\"", "slc-auto"])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "The editor ended with {status}");
    // An editor may write a new file with the usual permissions.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let d = store.load(name).map_err(one_line)?;
    report(store, &d, false);
    Ok(())
}

fn switch(store: &Store, args: &[OsString], on: bool) -> Result<()> {
    let (name, json) = one(args)?;
    let d = store.switch(name, on, Timestamp::now()).map_err(one_line)?;
    report(store, &d, json);
    Ok(())
}

fn remove(store: &Store, args: &[OsString]) -> Result<()> {
    let (flags, names): (Vec<_>, Vec<_>) = args.iter().cloned().partition(|a| a == "--delete-runs");
    let (name, _) = one(&names)?;
    let count = store.runs(name).unwrap_or_default().len();
    if count > 0 && flags.is_empty() {
        let what = format!("{name} has {count} recorded runs with their output.");
        if terminal::present() {
            ensure!(
                terminal::agrees(&format!("{what} Delete them too?"))?,
                "Nothing was removed"
            );
        } else {
            bail!("{what} Nothing was removed. To go ahead, add --delete-runs");
        }
    }
    store.remove(name).map_err(one_line)?;
    println!("Removed {name}");
    Ok(())
}

fn start(store: &Store, args: &[OsString]) -> Result<()> {
    let (name, json) = one(args)?;
    let d = store.load(name).map_err(one_line)?;
    let claim = Claim::by_hand(store, &d, Timestamp::now()).map_err(one_line)?;
    let id = claim.id;
    let started = claim.start(&Stores::user());
    let session = started.map_err(|e| one_line(format!("Run {id} failed. {e}")))?;
    if json {
        let run = store.runs(name).map_err(one_line)?;
        let run = run.iter().find(|r| r.id == id).context("The run is gone")?;
        print(&run_json(store, name, run));
    } else {
        let session = session.unwrap_or_default();
        println!("Run {id} of {name} started in session #{session}");
    }
    Ok(())
}

fn runs(store: &Store, args: &[OsString]) -> Result<()> {
    let (names, json) = words(args)?;
    let names = match names[..] {
        [] => store.names().map_err(one_line)?,
        [name] => {
            store.load(name).map_err(one_line)?;
            vec![name.to_owned()]
        }
        _ => bail!("Name one automation"),
    };
    let mut rows = vec![];
    // One damaged list does not hide the others.
    let mut problems = vec![];
    let single = names.len() == 1;
    for name in names {
        match store.runs(&name) {
            Ok(runs) => rows.extend(runs.into_iter().map(|run| (name.clone(), run))),
            Err(e) if single => return Err(one_line(e)),
            Err(e) => problems.push((name, e)),
        }
    }
    // The newest first.
    rows.sort_by_key(|(_, run)| std::cmp::Reverse((run.start, run.id)));
    if json {
        let rows = rows.iter().map(|(name, run)| run_json(store, name, run));
        let damaged = problems.iter();
        let damaged = damaged.map(|(name, e)| json!({"automation": name, "problem": e}));
        print(&Json::Array(damaged.chain(rows).collect()));
        return Ok(());
    }
    for (name, e) in &problems {
        eprintln!("{name}  !  {}", clean(e));
    }
    if rows.is_empty() && problems.is_empty() {
        eprintln!("No runs yet");
    }
    let width = rows.iter().map(|(n, _)| n.width()).max();
    let width = width.unwrap_or(0);
    for (name, run) in &rows {
        println!("{}  {}", pad(name, width), run_text(store, name, run));
    }
    Ok(())
}

/// The named run, or the last one that `fits`.
fn pick(
    store: &Store,
    args: &[OsString],
    fits: impl Fn(&Run) -> bool,
) -> Result<(String, Option<Run>)> {
    let (words, _) = words(args)?;
    let (name, id) = match words[..] {
        [name] => (name, None),
        [name, id] => {
            let id = id.trim_start_matches('#').parse::<u64>();
            (name, Some(id.ok().context("Expected the number of a run")?))
        }
        _ => bail!("Name an automation, and a run if you mean an older one"),
    };
    ensure!(
        store.path(name).exists(),
        "No automation named {name:?}. See slc auto list"
    );
    let mut runs = store.runs(name).map_err(one_line)?;
    let Some(id) = id else {
        return Ok((name.to_owned(), runs.into_iter().rfind(fits)));
    };
    let i = runs.iter().position(|r| r.id == id);
    let i = i.with_context(|| format!("No run {id} of {name}. See slc auto runs {name}"))?;
    Ok((name.to_owned(), Some(runs.swap_remove(i))))
}

fn logs(store: &Store, args: &[OsString]) -> Result<()> {
    let (_, json) = words(args)?;
    let printed = |r: &Run| r.session.is_some() || !r.note.is_empty();
    let (name, run) = pick(store, args, printed)?;
    let run = run.with_context(|| format!("{name} has not run yet"))?;
    let output = supervise::output(store, &name, &run).map_err(one_line)?;
    if json {
        print(&json!({"automation": name, "run": run.id, "output": output}));
        return Ok(());
    }
    // Standard output is the run's own.
    eprintln!("Run {} of {name} · {}", run.id, run.text());
    match output {
        Some(output) => println!("{output}"),
        None => eprintln!("Nothing was kept of its output"),
    }
    Ok(())
}

fn stop(store: &Store, args: &[OsString]) -> Result<()> {
    let name = args.first().and_then(|a| a.to_str()).unwrap_or_default();
    let there = |r: &Run| r.outcome.going() || store.open(name, r.id);
    let (name, run) = pick(store, args, there)?;
    let run = run.filter(there);
    let run = run.with_context(|| format!("No run of {name} has a session"))?;
    runner::stop(store, &name, &run).map_err(one_line)?;
    println!("Ended run {} of {name}", run.id);
    Ok(())
}

/// Automations are easily added and then never start.
fn hint(store: &Store) {
    if !scheduler::on(store) {
        eprintln!(
            "Nothing starts automations on time yet. Turn it on with slc auto service install"
        );
    }
}

fn service(store: &Store, args: &[OsString]) -> Result<()> {
    let words: Vec<_> = args.iter().map(|a| a.to_str().unwrap_or("?")).collect();
    let service = Service::user(&SERVICE).map_err(one_line)?;
    match words[..] {
        ["install", ref options @ ..] => {
            let known = |o: &&str| ["--dry-run", "--yes"].contains(o);
            ensure!(
                options.iter().all(known),
                "Unexpected option. See slc auto --help"
            );
            let files = service.files().map_err(one_line)?;
            for (path, text) in &files {
                println!("{}\n", path.display());
                for line in text.lines() {
                    println!("    {line}");
                }
                println!();
            }
            if options.contains(&"--dry-run") {
                return Ok(());
            }
            if !options.contains(&"--yes") {
                ensure!(
                    terminal::present(),
                    "Nothing was written. To write these files and turn the timer on, add --yes"
                );
                let question = "Write these files and turn the timer on?";
                ensure!(terminal::agrees(question)?, "Nothing was written");
            }
            // Turning it on must not start what was due before.
            let new = !scheduler::on(store);
            let now = Timestamp::now();
            if new {
                for (_, d) in store.list().map_err(one_line)? {
                    if let Ok(d) = d {
                        store.restart(&d, now).map_err(one_line)?;
                    }
                }
            }
            service
                .install(&files, &|words| SERVICE.call(words))
                .map_err(one_line)?;
            println!("Automations now start on time while you are logged in.");
            if cfg!(target_os = "linux") {
                println!("To start them without a login too, run loginctl enable-linger");
            }
            Ok(())
        }
        ["uninstall"] => {
            let gone = service
                .uninstall(&|words| SERVICE.call(words))
                .map_err(one_line)?;
            if gone.is_empty() {
                println!("The timer was not installed");
            }
            for path in gone {
                println!("Removed {}", path.display());
            }
            Ok(())
        }
        ["status"] | ["status", "--json"] => {
            let timer = service.active(&|words| SERVICE.call(words));
            if words.len() == 2 {
                print(
                    &json!({"timer": timer, "installed": service.installed(), "serve": scheduler::serving(store)}),
                );
                return Ok(());
            }
            println!(
                "{}",
                match (timer, service.installed(), scheduler::serving(store)) {
                    (true, ..) => "The timer starts automations on time",
                    (_, _, true) => "slc auto serve starts automations on time",
                    (_, true, _) => {
                        "The timer is installed but not running. Run slc auto service install again"
                    }
                    _ =>
                        "Nothing starts automations on time. Turn it on with slc auto service install",
                }
            );
            Ok(())
        }
        _ => bail!("Use slc auto service install, uninstall or status"),
    }
}
