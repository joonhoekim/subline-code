//! Commands and views shared by the local operator and members.
mod bridge;
mod browser;
mod preview;
mod process;
mod watch;
use crate::{cli, launch, sessions::clean};
use anyhow::{Context, Result, bail, ensure};
pub(crate) use preview::open_preview;
use std::{
    env,
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use subline_core::{Assignment, InboxItem, InboxKind, Member, Store, Task, random_key};
use subline_terminal_proto::{self as wire, Act, Activity, Told};

const HELP: &str = "slc task new GOAL [--after T1,T2] [--owner NAME] [--files SCOPE] [--expect CHECKS] [--repo DIR]
slc task follow-up RUN GOAL [--after T1,T2] [--owner NAME] [--files SCOPE] [--expect CHECKS]
slc task list [--ready] [--repo DIR]
slc task inbox [--repo DIR]
slc task watch [--after N|now] [--timeout SECONDS] [--repo DIR] [--json]
slc task show TASK
slc task preview RUN [--open | --screenshot PATH]
slc task start TASK [--request KEY] -- PROGRAM [ARG ...]
slc task reply QUESTION ANSWER
slc task accept RUN NOTE
slc task stop RUN REASON

Member commands (bound session only)
slc context [--run RUN]
slc ask QUESTION
slc wait QUESTION [--timeout SECONDS]
slc ack QUESTION
slc browser open URL | url | close
slc browser fill SELECTOR TEXT | click SELECTOR | screenshot PATH
slc finish SUMMARY --evidence TEXT [--preview URL | --tab]

Inbox and watch cover the task database unless --repo selects one worktree.
Watch reads one batch of events after a sequence number. The default wait is zero.
New tasks wait for all --after tasks to be accepted. --ready lists unstarted tasks.
Follow-up creates a new task in the accepted run's worktree. Start it separately.
Preview prints the pending URL. --open activates the submitted tab or opens a plain link.
--tab hands off the member's original browser tab until the lead accepts or stops the run.
Use --request KEY on a write to replay the same operation safely.
Place options after positional arguments and before --. A start appends the
brief as the last argument or substitutes a standalone {brief} argument.
Stop retires a run in the database only. Check the session before reassigning.";

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: i64,
    pub session: Option<u64>,
    pub title: String,
    pub state: String,
    pub detail: Vec<String>,
}

fn dependencies(task: &Task) -> String {
    task.dependencies
        .iter()
        .map(|d| format!("T{} {}", d.id, d.state))
        .collect::<Vec<_>>()
        .join(", ")
}

fn card(task: Task, lead: bool, dir: &Path) -> Card {
    let state = task.state().to_owned();
    let mut detail = vec![
        format!("Owner  {}", task.owner),
        format!("Files  {}", task.files),
        format!("Expected  {}", task.expected),
    ];
    if let Some(run) = task.follow_up {
        detail.push(format!("Follow-up to R{run}"));
    }
    if !task.dependencies.is_empty() {
        detail.push(format!("Prerequisites  {}", dependencies(&task)));
    }
    if lead && state == "pending" {
        detail.push(format!("slc task start T{} -- PROGRAM", task.id));
    }
    for (i, run) in task.runs.iter().enumerate() {
        let current = i == 0;
        let session = run
            .session
            .as_ref()
            .map(|s| format!("  ·  session #{s}"))
            .unwrap_or_default();
        detail.push(String::new());
        detail.push(format!("R{}  {}{session}", run.id, run.state));
        if lead
            && run.session.is_some()
            && (current || run.state == "stopped")
            && run.state != "closed"
        {
            detail.push(process_note(dir, run).into());
        }
        if lead && current && run.state == "stopped" {
            detail.push("Check for unfinished edits and background jobs before retrying.".into());
            detail.push(format!("slc task start T{} -- PROGRAM", task.id));
        }
        if run.state == "starting" {
            detail.push("Launch unconfirmed. Check the session before retiring this run.".into())
        }
        for q in &run.questions {
            detail.push(format!("Q{}  {}", q.id, q.body));
            if let Some(answer) = &q.answer {
                let delivery = if q.acknowledged {
                    "acknowledged"
                } else if q.delivered {
                    "delivered, awaiting acknowledgement"
                } else {
                    "awaiting delivery"
                };
                detail.push(format!("Reply · {delivery}  {answer}"));
            } else if lead && current && run.state == "running" {
                detail.push(format!("slc task reply Q{} 'ANSWER'", q.id));
            }
        }
        if let Some(result) = &run.result {
            detail.push(format!("Result  {result}"))
        }
        if let Some(evidence) = &run.evidence {
            detail.push(format!("Evidence  {evidence}"))
        }
        if let Some(url) = &run.preview {
            let label = if run.tab.is_some() {
                "Live tab"
            } else {
                "Preview"
            };
            detail.push(format!("{label}  {url}"));
            if lead && current && run.state == "review" {
                detail.push(format!("slc task preview R{} --open", run.id));
            }
        }
        if let Some(note) = &run.decision {
            detail.push(format!("Decision  {note}"))
        }
        if lead && current {
            if run.state == "closed" {
                detail.push(format!("slc task follow-up R{} 'GOAL'", run.id))
            }
            if run.state == "review" {
                detail.push(format!("slc task accept R{} 'NOTE'", run.id))
            }
            if matches!(run.state.as_str(), "review" | "starting" | "running") {
                detail.push(format!(
                    "slc task stop R{} 'REASON'  (does not end the session)",
                    run.id
                ))
            }
        }
    }
    let detail = detail
        .iter()
        .flat_map(|s| s.split('\n').map(clean))
        .collect();
    Card {
        id: task.id,
        session: task
            .runs
            .first()
            .and_then(|r| r.session.as_ref()?.parse().ok()),
        title: clean(&task.goal.replace('\n', " ")),
        state,
        detail,
    }
}

fn process_note(dir: &Path, run: &subline_core::Run) -> &'static str {
    match run
        .observation_key
        .as_deref()
        .map(|key| process::status(dir, key))
        .unwrap_or(process::Status::Unknown)
    {
        process::Status::Observing => "Member process  ·  supervisor active, exit unconfirmed",
        process::Status::Exited => "Member process  ·  direct command ended",
        process::Status::Unknown => "Member process  ·  unknown, check the session",
    }
}

pub(crate) fn state_dir() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("SUBLINE_CODE_STATE_DIR") {
        let dir = PathBuf::from(dir);
        ensure!(dir.is_absolute(), "SUBLINE_CODE_STATE_DIR must be absolute");
        return Ok(dir);
    }
    let home = || {
        env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME unavailable")
    };
    let base = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else if let Some(dir) = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        dir
    } else {
        home()?.join(".local/state")
    };
    Ok(base.join("subline-code"))
}

pub fn board(root: &Path) -> Result<Vec<Card>, String> {
    let read = || -> Result<Vec<Card>> {
        let dir = state_dir()?;
        let Some(store) = Store::reader(&dir)? else {
            return Ok(vec![]);
        };
        if is_member() {
            let binding = Binding::load()?;
            let task = store.context(&binding.member())?;
            return Ok(if task.root == root {
                vec![card(task, false, &dir)]
            } else {
                vec![]
            });
        }
        Ok(store
            .list(root)?
            .into_iter()
            .map(|t| card(t, true, &dir))
            .collect())
    };
    read().map_err(|e| clean(&e.to_string()))
}

pub(crate) fn is_member() -> bool {
    [
        "SUBLINE_CODE_RUN",
        "SUBLINE_CODE_TOKEN",
        "SUBLINE_CODE_TICKET",
        "SUBLINE_CODE_TASK",
        "SUBLINE_CODE_BIN",
    ]
    .iter()
    .any(|k| env::var_os(k).is_some())
}
fn session() -> Result<String> {
    Ok(subline_terminal_proto::env::own_session()
        .context("expected a subline-terminal session")?
        .0
        .to_string())
}

struct Binding {
    run: i64,
    session: String,
    token: String,
    daemon: PathBuf,
}
impl Binding {
    fn load() -> Result<Self> {
        Ok(Self {
            run: env::var("SUBLINE_CODE_RUN")
                .context("no run in this session")?
                .parse()?,
            session: session()?,
            token: env::var("SUBLINE_CODE_TOKEN").context("no member binding")?,
            daemon: wire::paths::local_socket_path(),
        })
    }
    fn member(&self) -> Member<'_> {
        Member {
            run: self.run,
            session: &self.session,
            token: &self.token,
        }
    }

    // Only publish the current database state. A retried ask may already have
    // been answered. The session list needs no question or evidence text.
    fn publish(&self, db: &Store) -> Result<()> {
        let task = db.context(&self.member())?;
        let (state, note) = match task.state() {
            "waiting" => (Activity::Waiting, format!("T{} · question", task.id)),
            "review" | "closed" => (Activity::Done, format!("T{}", task.id)),
            "running" | "answered" => (Activity::Busy, format!("T{}", task.id)),
            _ => return Ok(()),
        };
        let id = wire::SessionId(self.session.parse()?);
        let mut socket = crate::sessions::hello(wire::Stream::connect(&self.daemon)?)?;
        crate::sessions::act(
            &mut socket,
            id,
            Act::SetStatus(Told::status(Some((state, note)))),
        )?;
        Ok(())
    }
}

fn brief(task: &Task, run: i64, prefix: &str) -> String {
    let mut handover = String::new();
    if let Some(source) = task.follow_up {
        handover.push_str(&format!("Follow-up to R{source}. Read its accepted report with the context command below before editing.\n"));
    }
    if task.runs.len() > 1 {
        handover.push_str("Read previous decisions and evidence in context before editing. Earlier runs are read-only.");
    }
    format!("You are the assigned member for T{}, run R{run}. Work only on this task.
Worktree  {}
Goal  {}
Owner  {}
Files  {}
Expected evidence  {}
{handover}

If SUBLINE_TERMINAL_ID identifies this session and subline-terminal is available, use
subline-terminal status busy 'SHORT TASK TITLE'
when starting work or changing focus. Describe the current work in a few words. Keep private details out of the title.

Use these exact command prefixes in this session. Replace placeholders with actual values.
{prefix} context --run R{run}
{prefix} ask 'QUESTION' --request unique-question-id
{prefix} wait Q_NUMBER --timeout 60
{prefix} ack Q_NUMBER
{prefix} finish 'SUMMARY' --evidence 'FILES AND CHECKS' --request final

For a local web preview, add --preview 'http://127.0.0.1:PORT/PATH' to finish. To submit a live tab, use the same prefix with browser open URL, browser fill SELECTOR TEXT, browser click SELECTOR or browser screenshot PATH. Add --tab to finish to hand off the original tab. Omit credentials and private tokens.

Use the question ID returned by ask. Repeat wait after a timeout. Acknowledge only after reading a reply. Use the same request ID for retries, a new one for each new question. Do not share session credentials or delegate further.",
        task.id,task.root.display(),task.goal,task.owner,task.files,task.expected)
}

// Keep prior evidence out of process arguments. Only the explicitly linked report
// is part of the new assignment, not the source session's other attempts or mail.
fn handoff(db: &Store, task: &Task) -> Result<()> {
    let Some(run) = task.follow_up else {
        return Ok(());
    };
    let source = db.task_for_run(run)?;
    let report = source
        .runs
        .first()
        .filter(|r| r.id == run && r.state == "closed" && source.root == task.root)
        .context("follow-up source unavailable")?;
    println!("Accepted report T{} R{run} (reference only)", source.id);
    for (label, text) in [
        ("Goal", source.goal.as_str()),
        ("Result", report.result.as_deref().unwrap_or_default()),
        ("Evidence", report.evidence.as_deref().unwrap_or_default()),
        ("Decision", report.decision.as_deref().unwrap_or_default()),
    ] {
        println!("{label}");
        for line in text.lines() {
            println!("  {}", clean(line));
        }
    }
    Ok(())
}

fn bootstrap(command: &[String]) -> Result<()> {
    let (program, args) = command.split_first().context("missing member command")?;
    let run = env::var("SUBLINE_CODE_RUN")?.parse()?;
    let session = session()?;
    let dir = state_dir()?;
    let mut db = Store::open(&dir)?;
    let token = db.register(run, &env::var("SUBLINE_CODE_TICKET")?, &session)?;
    // This is supplementary evidence. An unavailable monitor leaves the status unknown.
    let mut monitor = None;
    let result = (|| -> Result<_> {
        let task = db.context(&Member {
            run,
            session: &session,
            token: &token,
        })?;
        monitor = task
            .runs
            .first()
            .and_then(|r| r.observation_key.as_deref())
            .and_then(|key| process::Monitor::begin(&dir, key).ok());
        ensure!(env::current_dir()? == task.root, "member worktree mismatch");
        let bridge = bridge::Bridge::start(&dir, run, &session, &token)?;
        // The launch has already succeeded. Losing the list connection must
        // never restart a member or invalidate a recorded task transition.
        if let Ok(parent) = env::var("SUBLINE_CODE_PARENT")
            && let Ok(parent) = parent.parse()
            && let Some(id) = wire::env::own_session()
            && let Ok(mut socket) = crate::sessions::connect()
        {
            let _ = crate::sessions::act(&mut socket, id, Act::SetParent(Some(parent)));
        }
        let binding = Binding {
            run,
            session: session.clone(),
            token: token.clone(),
            daemon: wire::paths::local_socket_path(),
        };
        let _ = binding.publish(&db);
        let text = brief(&task, run, &bridge::prefix(&bridge.path)?);
        let mut cmd = Command::new(program);
        let mut inserted = false;
        for arg in args {
            if arg == "{brief}" {
                cmd.arg(&text);
                inserted = true
            } else {
                cmd.arg(arg);
            }
        }
        if !inserted {
            cmd.arg(text);
        }
        cmd.env_remove("SUBLINE_CODE_TICKET")
            .env_remove("SUBLINE_CODE_PARENT")
            .env("SUBLINE_CODE_TOKEN", token)
            .env("SUBLINE_CODE_BIN", env::current_exe()?)
            .env("SUBLINE_CODE_TASK", task.id.to_string());
        Ok((cmd.spawn().context("could not start member")?, bridge))
    })();
    let (mut child, _bridge) = match result {
        Ok(child) => child,
        Err(e) => {
            if let Some(monitor) = monitor {
                let _ = monitor.exited();
            }
            db.exit(run, &format!("Member setup failed: {e:#}"))?;
            return Err(e);
        }
    };
    drop(db);
    // A dying monitor is not evidence the child stopped. Only act on a known exit.
    let status = child.wait()?;
    if let Some(monitor) = monitor {
        let _ = monitor.exited();
    }
    let mut db = Store::open(&dir)?;
    let missing = db.exit(run, &format!("Exited without a report ({status})"))?;
    ensure!(!missing, "member exited without reporting");
    ensure!(status.success(), "member exited with {status}");
    Ok(())
}

fn id(s: &str, prefix: char) -> Result<i64> {
    let value: i64 = s
        .strip_prefix(prefix)
        .unwrap_or(s)
        .parse()
        .with_context(|| format!("expected {prefix} followed by a number"))?;
    ensure!(value > 0, "expected a positive ID");
    Ok(value)
}
fn print_card(c: Card) {
    println!(
        "T{}  {}  {}\n{}",
        c.id,
        c.state,
        c.title,
        c.detail.join("\n")
    )
}

fn print_inbox(item: InboxItem) {
    let line = |s: &str| clean(&s.replace('\n', " "));
    println!(
        "T{}  R{}  {}  {}  {}",
        item.task,
        item.run,
        line(&item.root.to_string_lossy()),
        line(&item.owner),
        line(&item.goal)
    );
    match item.kind {
        InboxKind::Question { id, body } => println!("  Q{id}  question  {}", line(&body)),
        InboxKind::Review {
            result,
            evidence,
            preview,
            tab,
        } => {
            println!("  review  {}", line(&result));
            println!("  Evidence  {}", line(&evidence));
            if let Some(url) = preview {
                let label = if tab.is_some() { "Live tab" } else { "Preview" };
                println!("  {label}  {}", line(&url));
            }
        }
        InboxKind::Undelivered {
            id,
            body,
            answer,
            delivered,
        } => {
            let status = if delivered {
                "delivered, unacknowledged"
            } else {
                "undelivered"
            };
            println!("  Q{id}  stopped  {}", line(&body));
            println!("  Reply · {status}  {}", line(&answer));
        }
    }
}

fn worktree(path: &str) -> Result<PathBuf> {
    let (i, trees) = cli::discover(Path::new(path))?;
    Ok(trees[i].root.clone())
}

// The member can register even if the daemon's attachment reply was lost.
// Reconcile just this attempt, without issuing another creation request.
fn confirm_start(db: &Store, task: i64, run: i64, error: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let current = db.task(task)?;
        let Some(attempt) = current.runs.first().filter(|r| r.id == run) else {
            bail!("R{run} is no longer current. Check task show T{task}");
        };
        match attempt.state.as_str() {
            "running" | "review" | "closed" => return Ok(()),
            "stopped" => bail!("R{run} stopped. Check task show T{task} before a new attempt"),
            _ if start.elapsed() < Duration::from_secs(3) => {
                thread::sleep(Duration::from_millis(50))
            }
            _ => bail!(
                "R{run} launch unconfirmed: {}. Registration may still arrive. Check task show T{task} and the session before retrying.",
                clean(error)
            ),
        }
    }
}

struct Options(Vec<String>);
impl Options {
    fn flag(&mut self, flag: &str) -> bool {
        if let Some(i) = self.0.iter().position(|s| s == flag) {
            self.0.remove(i);
            true
        } else {
            false
        }
    }
    fn take(&mut self, flag: &str) -> Result<Option<String>> {
        let Some(i) = self.0.iter().position(|s| s == flag) else {
            return Ok(None);
        };
        ensure!(i + 1 < self.0.len(), "missing value for {flag}");
        self.0.remove(i);
        Ok(Some(self.0.remove(i)))
    }
    fn checkout(&mut self) -> Result<PathBuf> {
        worktree(self.take("--repo")?.as_deref().unwrap_or("."))
    }
    fn done(self) -> Result<()> {
        ensure!(
            self.0.is_empty(),
            "unexpected arguments, see slc task --help"
        );
        Ok(())
    }
}

pub fn handles(args: &[OsString]) -> bool {
    match args.first().and_then(|s| s.to_str()) {
        Some(
            "task" | "ask" | "wait" | "ack" | "finish" | "__member" | "__tab_owner" | "--via"
            | "browser",
        ) => true,
        Some("context") => is_member() || args.get(1).is_some_and(|a| a == "--run"),
        _ => false,
    }
}

pub fn run(args: Vec<OsString>) -> Result<()> {
    let args = args
        .into_iter()
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("expected UTF-8 arguments"))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut a = args.as_slice();
    if a[0] == "__member" {
        return bootstrap(&a[1..]);
    }
    if a[0] == "__tab_owner" {
        return browser::serve();
    }
    let via = if a[0] == "--via" {
        ensure!(
            a.len() >= 3
                && matches!(
                    a[2].as_str(),
                    "context" | "ask" | "wait" | "ack" | "finish" | "browser"
                ),
            "expected a member command"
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
        println!("{HELP}");
        return Ok(());
    }
    let op = a[0].as_str();
    if !lead && op == "browser" {
        let (dir, binding) = match via {
            Some(path) => bridge::connect(path)?,
            None => (state_dir()?, Binding::load()?),
        };
        let db = Store::reader(&dir)?.context("task database unavailable")?;
        return browser::command(&dir, &db, &binding.member(), &a[1..]);
    }
    ensure!(
        lead == matches!(
            op,
            "new"
                | "follow-up"
                | "list"
                | "inbox"
                | "watch"
                | "show"
                | "preview"
                | "start"
                | "accept"
                | "stop"
                | "reply"
        ),
        "unknown command, see slc task --help"
    );
    ensure!(
        !lead || !is_member(),
        "use member commands inside an assigned session"
    );
    let n = match op {
        "list" | "inbox" | "watch" | "context" => 0,
        "reply" | "accept" | "stop" | "follow-up" => 2,
        _ => 1,
    };
    ensure!(a.len() > n, "missing arguments, see slc task --help");
    let (pos, rest) = a.split_at(n + 1);
    let (opts, command) = if op == "start" {
        let i = rest
            .iter()
            .position(|s| s == "--")
            .context("expected -- PROGRAM [ARG ...]")?;
        (&rest[..i], &rest[i + 1..])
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
        let m = binding.member();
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
                println!("{}", brief(&t, m.run, &prefix));
                handoff(&db, &t)?;
                print_card(card(t, false, &dir))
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
                let run = if tab {
                    browser::finish(&mut db, &m, &pos[1], &evidence, &key)?
                } else {
                    db.finish_with_preview(&m, &pos[1], &evidence, preview.as_deref(), &key)?
                };
                println!("R{run}")
            }
            _ => bail!("unknown member command"),
        }
        if matches!(op, "ask" | "ack" | "wait" | "finish") {
            let _ = binding.publish(&db);
        }
        return Ok(());
    }
    match op {
        "watch" => watch::run(&db, options)?,
        "preview" => preview::run(&db, id(&pos[1], 'R')?, options)?,
        "new" | "follow-up" => {
            let (goal, source, root, owner, files, expected) = if op == "follow-up" {
                let run = id(&pos[1], 'R')?;
                let parent = db.task_for_run(run)?;
                (
                    &pos[2],
                    Some(run),
                    parent.root,
                    parent.owner,
                    parent.files,
                    parent.expected,
                )
            } else {
                (
                    &pos[1],
                    None,
                    options.checkout()?,
                    "member".into(),
                    "Only files required by the goal".into(),
                    "Changed files and verification results".into(),
                )
            };
            let after = options
                .take("--after")?
                .map(|ids| {
                    ids.split(',')
                        .map(|s| id(s.trim(), 'T'))
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?
                .unwrap_or_default();
            let owner = options.take("--owner")?.unwrap_or(owner);
            let files = options.take("--files")?.unwrap_or(files);
            let expected = options.take("--expect")?.unwrap_or(expected);
            options.done()?;
            println!(
                "T{}",
                db.create_after(
                    Assignment {
                        root: &root,
                        goal,
                        owner: &owner,
                        files: &files,
                        expected: &expected
                    },
                    &after,
                    source,
                    &key
                )?
            )
        }
        "list" => {
            let root = options.checkout()?;
            let ready = options.flag("--ready");
            options.done()?;
            for t in db.list(&root)? {
                if ready && t.state() != "pending" {
                    continue;
                }
                let reason = if t.state() == "blocked" {
                    format!("  [{}]", dependencies(&t))
                } else {
                    String::new()
                };
                println!("T{}  {}  {}{}", t.id, t.state(), clean(&t.goal), reason)
            }
        }
        "inbox" => {
            let root = options
                .take("--repo")?
                .as_deref()
                .map(worktree)
                .transpose()?;
            options.done()?;
            for item in db.inbox(root.as_ref().map(std::slice::from_ref))? {
                print_inbox(item);
            }
        }
        "show" => {
            options.done()?;
            print_card(card(db.task(id(&pos[1], 'T')?)?, true, &dir))
        }
        "start" => {
            options.done()?;
            let task = id(&pos[1], 'T')?;
            let root = db.task(task)?.root;
            let claim = db.claim(task, command, &key)?;
            if let Some(ticket) = claim.ticket {
                match launch::launch(&root, &dir, claim.id, &ticket, command) {
                    Ok(()) => (),
                    Err(launch::LaunchError::Rejected(e)) => {
                        if db.reject_launch(claim.id, &format!("Launch failed: {}", clean(&e)))? {
                            bail!("R{} could not launch: {}", claim.id, clean(&e))
                        }
                        confirm_start(&db, task, claim.id, &e)?
                    }
                    Err(launch::LaunchError::Unconfirmed(e)) => {
                        confirm_start(&db, task, claim.id, &e)?
                    }
                }
            }
            println!("R{}", claim.id)
        }
        "reply" => {
            options.done()?;
            println!("Q{}", db.reply(id(&pos[1], 'Q')?, &pos[2], &key)?)
        }
        "accept" | "stop" => {
            options.done()?;
            let run = db.decide(id(&pos[1], 'R')?, op == "accept", &pos[2], &key)?;
            println!("R{run}");
            if op == "stop" {
                if let Ok(task) = db.task_for_run(run)
                    && let Some(attempt) = task.runs.iter().find(|r| r.id == run)
                {
                    eprintln!("{}", process_note(&dir, attempt));
                }
                eprintln!("Run retired. Check the old process before reassigning.")
            }
        }
        _ => bail!("unknown task command"),
    }
    Ok(())
}
