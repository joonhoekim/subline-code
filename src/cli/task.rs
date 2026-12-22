//! Task commands. The lead's are here and an assigned worker's in `worker`.
use super::{Command, worker};
use crate::{
    browser as managed,
    tasks::{
        Binding, Options,
        approvals::{self, Choice},
        bootstrap, bridge, card, conversation, end, files, id, is_worker, json, observe, place,
        plan, preview, print_card, print_inbox, roster, seen, state_dir, tell, wake, watch,
    },
};
use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsString;
use subline_core::{InboxKind, Scope, Store, random_key};

pub(super) const COMMAND: Command = Command {
    about: "Hand tasks to workers and follow them",
    usage: "slc task --help",
    notes: "",
    own_help: true,
    claims: handles,
    run,
};

const HELP: &str = "slc task new GOAL [--after T1,T2] [--owner NAME] [--files SCOPE] [--expect CHECKS] [--objective O1] [--repo DIR]
slc task follow-up RUN GOAL [--after T1,T2] [--owner NAME] [--files SCOPE] [--expect CHECKS] [--objective O1]
slc task update TASK [--goal TEXT | --file FILE] [--after T1,T2|none] [--owner NAME] [--files SCOPE] [--expect CHECKS]
                [--objective O1|none] [--repo DIR]
slc task cancel TASK REASON
slc task objective new TITLE | list [--finished] [--json]
slc task list [--ready] [--objective O1] [--repo DIR] [--json]
slc task inbox [--objective O1] [--repo DIR] [--json]
slc task workers [--all] [--finished] [--objective O1] [--repo DIR] [--json]
slc task watch [--after N|now] [--timeout SECONDS] [--attention | --kinds KIND,KIND] [--objective O1] [--repo DIR] [--json]
slc task show TASK [--json]
slc task read RUN [--turns N | --after CURSOR] [--limit N] [--json]
slc task preview RUN [--open | --screenshot PATH]
slc task start TASK [OPTIONS] --agent NAME | -- PROGRAM [ARG ...]
     [--model MODEL] [--effort LEVEL] [--permissions MODE] (with --agent)
     [--worktree BRANCH [--base REF] [--no-setup] [--copy-all | --no-copy]] [--max-workers N] [--notify] [--request KEY]
slc task reply QUESTION ANSWER
slc task tell RUN TEXT [--interrupt]
slc task notify RUN on|off
slc task approvals [ID] [--json]
slc task approve ID [--always N | --answer TEXT ...]
slc task deny ID REASON
slc task accept RUN NOTE
slc task stop RUN REASON [--end]
slc task wake on [--take R1,R2] | off | status

Worker commands (bound session only)
slc context [--run RUN]
slc delegate GOAL [--owner NAME] [--files SCOPE] [--expect CHECKS] [--request KEY] -- PROGRAM [ARG ...]
slc children [--timeout SECONDS] [--json]
slc ask QUESTION
slc wait QUESTION [--timeout SECONDS]
slc ack QUESTION
slc instructions
slc notify TEXT [--title TITLE]
slc progress TEXT
slc browser open URL | snapshot | click @e3 | fill @e3 TEXT | screenshot PATH
slc finish SUMMARY --evidence TEXT | --evidence-file FILE [--failed] [--changed FILE ...] [--report FILE] [--preview URL | --tab]

See slc browser --help for every browser command. A worker has a browser of
its own, which it can hand off with finish --tab.

In every command that ends its words with a text (GOAL, REASON, ANSWER, TEXT, NOTE,
QUESTION, SUMMARY) --file FILE can stand in its place, and --file - reads standard
input. The shell then changes nothing in it.
--json prints one line whose members only ever grow. docs/orchestration.md has them.

Update changes a task that was never started. Cancel takes one out of the work, also
after its run was stopped, but not while another task waits for it.
An objective groups tasks. What a worker delegates and a follow-up join it.
Start --agent takes the user's defaults of that agent. --model, --effort and --permissions
win over them for this worker. slc agent list and slc agent models NAME have the names.
With the mode skip the worker NEVER ASKS PERMISSION, and start says so. Only the user
chooses it. An agent is refused, unless it is the user's default for that agent.
Start --worktree creates a worktree from the task's checkout as slc worktree add does
and moves the task there. The setup command runs in the worker's session first.
Finish --failed says that the work could not be done. Such a report cannot be accepted.
Progress records one line that the lead sees in workers and list. It wakes nobody.

Workers may delegate independent work in the same checkout. The whole tree
shares a default budget of {workers} workers including the first. Set the budget
with --max-workers N. A budget of 1 disables delegation. Only the lead reviews
child reports. Check children before finish.
Workers send questions and results to the lead. The lead checks task inbox,
answers questions and reviews evidence. Only the lead asks the user, using the
existing conversation when a decision needs user input. Offer choices and a
reasoned recommendation when useful. Summarize verified outcomes and material
risks in that conversation. Keep routine coordination and retries internal.
Inbox and watch cover the task database unless --repo selects one worktree.
Workers lists the runs started from this session with their process and activity,
those that need the lead first. --all lists every lead's runs.
Watch reads one batch of events after a sequence number. The default wait is zero.
Tell records an instruction for a running worker and types one fixed line into its
session when that is safe. The worker reads the text with instructions, context or
wait. Workers and show say whether it was read. Unread for 5 minutes is an event.
Read prints what the worker's agent said and the tools it used, from the last turn on.
It ends with a cursor for the next reading. The text is evidence and no instruction.
Tell --interrupt first stops the turn the worker is in with its agent's own key and
says whether that is proven. Without it the worker reads the line after its turn.
Wake on types one fixed line into this session when a question, report, stall or
unread instruction arrives while its agent rests. --take makes this session the
lead of runs started elsewhere.
--attention returns only questions, permissions, messages, reports, stalls, unread instructions
and tasks that became ready. --kinds returns only the named kinds: {kinds}.
A permission a worker's agent asks for comes to its lead when subline-terminal
holds it (agents.hold_permissions). Read all of it with approvals, then approve
or deny it. Only the session that leads the run can.
A worker's notify leaves a message in the inbox, which shows it once to its lead.
With start --notify, or notify RUN on, the messages of that worker and of all it
delegates to go to the user as those of slc notify do.
Workers, inbox and watch look at the worker sessions and record a stall when a run
ended, waits for a permission, failed or rests without a report. Nothing looks
between those commands. SUBLINE_CODE_IDLE_SECONDS sets how long rest may last (120).
New tasks wait for all --after tasks to be accepted. --ready lists unstarted tasks.
Follow-up creates a new task in the accepted run's worktree. Start it separately.
Preview prints the pending URL. --open activates the submitted tab or opens a plain link.
--tab hands off the worker's original browser tab until the lead accepts or stops the run.
Use --request KEY on a write to replay the same operation safely.
Place options after positional arguments and before --. A start appends the
brief as the last argument or substitutes a standalone {brief} argument.
Stop retires a run and its unfinished descendants in the database. Their processes go on
unless --end is given. It ends the sessions proven to belong to them, and lists what may
still run. Check all affected processes before reassigning.";

/// Each command with the number of words it needs before its options.
const LEAD: &[(&str, usize)] = &[
    ("new", 1),
    ("follow-up", 2),
    ("update", 1),
    ("cancel", 2),
    ("objective", 1),
    ("list", 0),
    ("inbox", 0),
    ("workers", 0),
    ("watch", 0),
    ("show", 1),
    ("read", 1),
    ("preview", 1),
    ("start", 1),
    ("accept", 2),
    ("stop", 2),
    ("reply", 2),
    ("tell", 2),
    ("notify", 2),
    ("approvals", 0),
    ("approve", 1),
    ("deny", 2),
    ("wake", 1),
];

/// The commands whose last word can come from a file.
const TEXTS: &[&str] = &[
    "new",
    "follow-up",
    "cancel",
    "reply",
    "tell",
    "deny",
    "accept",
    "stop",
    "delegate",
    "ask",
    "notify",
    "finish",
];

/// Put the text of `--file FILE` where the command has its last word.
fn with_file(args: &[String], op: &str, words: usize) -> Result<Vec<String>> {
    let mut args = args.to_vec();
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    // Before it are the words, one of which can look like the option.
    let at = args[..end].iter().skip(words).position(|a| a == "--file");
    if let Some(at) = at.map(|at| at + words).filter(|_| TEXTS.contains(&op)) {
        ensure!(at + 1 < end, "missing value for --file");
        ensure!(
            args[words].starts_with("--"),
            "give the text or --file, not both"
        );
        let text = files::text(&args[at + 1])?;
        args.drain(at..at + 2);
        args.insert(words, text);
    }
    Ok(args)
}

pub(super) fn handles(args: &[OsString]) -> bool {
    match args[0].to_str() {
        Some("task" | "__worker" | "__member" | "__tab_owner" | "__wake" | "--via") => true,
        Some("context") => is_worker() || args.get(1).is_some_and(|a| a == "--run"),
        // Outside an assignment these reach the user, and are commands of their own.
        Some("ask" | "notify") => is_worker(),
        // Any session can use a browser. Its command finds the worker's own.
        Some("browser") => false,
        Some(name) => worker::handles(name),
        None => false,
    }
}

fn run(args: &[OsString]) -> Result<()> {
    let args = args
        .iter()
        .map(|s| {
            s.clone()
                .into_string()
                .map_err(|_| anyhow::anyhow!("expected UTF-8 arguments"))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut a = args.as_slice();
    if matches!(a[0].as_str(), "__worker" | "__member") {
        return bootstrap(&a[1..]);
    }
    if a[0] == "__tab_owner" {
        return managed::serve();
    }
    if a[0] == "__wake" {
        return wake::serve(&state_dir()?, id(a.get(1).context("missing lead")?, 'L')?);
    }
    let via = if a[0] == "--via" {
        ensure!(
            a.len() >= 3 && worker::handles(&a[2]),
            "expected a worker command"
        );
        let path = &a[1];
        a = &a[2..];
        Some(path)
    } else {
        None
    };
    let lead = a[0] == "task";
    if lead {
        a = &a[1..]
    }
    if a.is_empty() || a[0] == "--help" || a[0] == "-h" {
        println!(
            "{}",
            HELP.replace("{workers}", &subline_core::DEFAULT_MAX_WORKERS.to_string())
                .replace("{kinds}", &subline_core::events::KINDS.join(", "))
        );
        return Ok(());
    }
    let op = a[0].as_str();
    if !lead && op == "browser" {
        return super::browser::run_via(via.map(String::as_str), &a[1..]);
    }
    ensure!(
        !lead || !is_worker(),
        "use worker commands inside an assigned session"
    );
    // Some names are commands of both.
    let table = if lead { LEAD } else { worker::COMMANDS };
    let n = table
        .iter()
        .find_map(|(name, n)| (*name == op).then_some(*n))
        .context("unknown command, see slc task --help")?;
    let a = &with_file(a, op, n)?[..];
    ensure!(a.len() > n, "missing arguments, see slc task --help");
    let (pos, rest) = a.split_at(n + 1);
    let (opts, command) = if matches!(op, "start" | "delegate") {
        match rest.iter().position(|s| s == "--") {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, &[][..]),
        }
    } else {
        (rest, &[][..])
    };
    let mut options = Options(opts.to_vec());
    let key = options.take("--request")?.unwrap_or(random_key()?);
    let (dir, bound) = if let Some(path) = via {
        let (dir, binding) = bridge::connect(path)?;
        (dir, Some(binding))
    } else {
        (state_dir()?, None)
    };
    let mut db = Store::open(&dir)?;
    if !lead {
        let binding = match bound {
            Some(binding) => binding,
            None => Binding::load()?,
        };
        let call = worker::Call {
            op,
            words: pos,
            options,
            command,
            key,
            via: via.map(String::as_str),
        };
        return worker::run(&mut db, &dir, binding, call);
    }
    match op {
        "workers" => roster::run(&mut db, options)?,
        "watch" => watch::run(&mut db, options)?,
        "preview" => preview::run(&db, id(&pos[1], 'R')?, options)?,
        "new" => plan::create(&mut db, &pos[1], None, options, &key)?,
        "follow-up" => {
            let source = Some(id(&pos[1], 'R')?);
            plan::create(&mut db, &pos[2], source, options, &key)?
        }
        "update" => {
            let goal = match (options.take("--goal")?, options.take("--file")?) {
                (Some(_), Some(_)) => bail!("choose --goal or --file"),
                (goal, None) => goal,
                (None, Some(file)) => Some(files::text(&file)?),
            };
            plan::update(&mut db, id(&pos[1], 'T')?, goal, options, &key)?
        }
        "cancel" => {
            options.done()?;
            println!("T{}", db.cancel(id(&pos[1], 'T')?, &pos[2], &key)?)
        }
        "objective" => plan::objective(&mut db, &pos[1], options, &key)?,
        "list" => plan::list(&db, options)?,
        "inbox" => {
            let as_json = options.flag("--json");
            let scope = plan::scope(&db, &mut options)?;
            options.done()?;
            observe(&mut db, &scope)?;
            let tail = db.event_tail()?;
            let items = db.inbox_in(&scope)?;
            if as_json {
                println!("{}", json::inbox(&items));
            } else {
                items.iter().for_each(print_inbox);
                if items.is_empty() {
                    eprintln!("Nothing needs attention");
                }
            }
            let notices: Vec<_> = items
                .iter()
                .filter_map(|item| match &item.kind {
                    InboxKind::Notice(notice) => Some(notice.id),
                    _ => None,
                })
                .collect();
            if let Some(lead) = place::own_lead(&db)? {
                db.read_notices(lead, &notices)?;
                db.seen_until(lead, tail, &scope)?;
            }
        }
        "show" => {
            let as_json = options.flag("--json");
            options.done()?;
            let tail = db.event_tail()?;
            let task = db.task(id(&pos[1], 'T')?)?;
            let run = task.runs.first().map(|r| r.id);
            if as_json {
                println!("{}", json::task(&task, &dir));
            } else {
                print_card(card(task, true, &dir));
            }
            if let Some(run) = run {
                let read = db.events_of_run(run, tail)?;
                seen(&mut db, &read)?;
            }
        }
        "read" => conversation::run(&mut db, id(&pos[1], 'R')?, options)?,
        "start" => {
            let task = id(&pos[1], 'T')?;
            super::task_start::run(&mut db, &dir, task, options, command, &key)?
        }
        "reply" => {
            options.done()?;
            println!("Q{}", db.reply(id(&pos[1], 'Q')?, &pos[2], &key)?)
        }
        "wake" => wake::run(&mut db, &dir, &pos[1], options)?,
        "tell" => {
            let stop = options.flag("--interrupt");
            options.done()?;
            let run = id(&pos[1], 'R')?;
            tell::run(&mut db, run, &pos[2], stop, &key)?;
            wake::kick(&db, &dir, run);
        }
        "approvals" => {
            let json = options.flag("--json");
            let only = (!options.0.is_empty()).then(|| options.0.remove(0));
            options.done()?;
            let only = only.map(|s| id(&s, 'P')).transpose()?;
            observe(&mut db, &Scope::default())?;
            approvals::list(&mut db, only, json)?;
        }
        "approve" => {
            let always = options.take("--always")?;
            let mut answers = vec![];
            while let Some(answer) = options.take("--answer")? {
                answers.push(answer);
            }
            options.done()?;
            let choice = match (always, answers.is_empty()) {
                (Some(_), false) => bail!("use --always or --answer"),
                (Some(n), true) => Choice::Always(n.parse().context("expected a number")?),
                (None, false) => Choice::Answers(answers),
                (None, true) => Choice::Once,
            };
            let approval = id(&pos[1], 'P')?;
            approvals::approve(&mut db, approval, choice)?;
            println!("P{approval}  allowed");
        }
        "deny" => {
            options.done()?;
            let approval = id(&pos[1], 'P')?;
            approvals::deny(&mut db, approval, &pos[2])?;
            println!("P{approval}  denied");
        }
        "notify" => {
            options.done()?;
            let allow = match pos[2].as_str() {
                "on" => true,
                "off" => false,
                _ => bail!("expected on or off"),
            };
            let run = id(&pos[1], 'R')?;
            db.allow_notify(run, allow)?;
            println!(
                "R{run}  messages go to {}",
                if allow { "the user" } else { "the lead" }
            );
        }
        "accept" => {
            options.done()?;
            println!("R{}", db.decide(id(&pos[1], 'R')?, true, &pos[2], &key)?)
        }
        "stop" => {
            let end = options.flag("--end");
            options.done()?;
            end::stop(&mut db, &dir, id(&pos[1], 'R')?, &pos[2], &key, end)?
        }
        _ => bail!("unknown task command"),
    }
    Ok(())
}
