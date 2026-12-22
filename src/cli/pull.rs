//! Pull requests of worktrees, and a wait for news about one.
mod act;
mod read;

use super::Command;
use crate::forge::pulls;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use subline_forge::{
    Client, Problem, Reference, clock,
    link::What,
    watch::{self, Cursor, Event, Start, Until},
};

pub(super) const COMMAND: Command = Command {
    about: "Read, create, answer and merge pull requests",
    usage: "slc pr status [--repo FOLDER] [--json]
slc pr view|checks|diff [NUMBER|URL] [--repo FOLDER] [--json]
slc pr log [NUMBER|URL] [--job NAME|ID] [--all] [--repo FOLDER] [--json]
slc pr list [SEARCH ...] [--state open|closed|all] [--mine|--to-review] [--everywhere] [--limit N] [--repo FOLDER] [--json]
slc pr create [--title TEXT] [--body TEXT|--body-file FILE|-] [--base BRANCH] [--draft] [--quick-actions] [--yes] [--repo FOLDER] [--json]
slc pr comment [NUMBER|URL] --body TEXT|--body-file FILE|- [--thread ID] [--quick-actions] [--yes] [--repo FOLDER] [--json]
slc pr resolve|unresolve [NUMBER|URL] --thread ID [--yes] [--repo FOLDER] [--json]
slc pr rerun [NUMBER|URL] --job NAME|ID|failed [--yes] [--repo FOLDER] [--json]
slc pr merge [NUMBER|URL] [--method merge|squash|rebase] [--auto|--cancel-auto] [--head COMMIT] [--delete-branch|--keep-branch] [--yes] [--repo FOLDER] [--json]
slc pr ready|close|reopen [NUMBER|URL] [--yes] [--repo FOLDER] [--json]
slc pr watch [NUMBER|URL] [--until checks|review|merged|any] [--timeout SECONDS] [--after CURSOR|now|start] [--repo FOLDER] [--json]",
    notes: "pr watch waits until something happens to the pull request of the worktree and
prints it with a cursor. Pass the cursor to --after to continue without a gap.
The commands from pr create to pr reopen change the service. They show what is
sent and ask. Without a terminal they do nothing unless --yes is there. On GitLab
a line such as /merge or /close acts when it is sent. pr create and pr comment
refuse a text with one unless --quick-actions says that it is meant.",
    own_help: false,
    claims: |args| args[0] == "pr",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    let mut options = super::words(&args[1..])?;
    let as_json = options.flag("--json");
    let root = PathBuf::from(options.take("--repo")?.unwrap_or_else(|| ".".into()));
    if options.0.is_empty() {
        return Err(super::invalid());
    }
    match options.0.remove(0).as_str() {
        "status" => {
            if !options.0.is_empty() {
                return Err(super::invalid());
            }
            status(&root, as_json)
        }
        "watch" => {
            let until = options.take("--until")?;
            let until = until.as_deref().unwrap_or("any");
            let until = Until::parse(until).ok_or_else(super::invalid)?;
            let timeout = options.take("--timeout")?.map(|t| t.parse()).transpose();
            let timeout = timeout.context("expected seconds for --timeout")?;
            let after = options.take("--after")?;
            super::no_flags(&options)?;
            ensure!(options.0.len() <= 1, "expected one pull request");
            let (client, number) = target(&root, options.0.first())?;
            let watch = Watch {
                until,
                timeout: timeout.map(Duration::from_secs),
                as_json,
                after,
            };
            let clock = Instant::now();
            let mut out = io::stdout().lock();
            watch.run(&client, number, &mut out, || clock.elapsed(), thread::sleep)
        }
        word if read::WORDS.contains(&word) => read::run(word, &root, options, as_json),
        word if act::WORDS.contains(&word) => act::run(word, &root, options, as_json),
        _ => Err(super::invalid()),
    }
}

/// The checkout at `root` and all worktrees of its project.
fn project(root: &Path) -> Result<(PathBuf, Vec<(PathBuf, String)>)> {
    let (i, trees) = super::discover(root)?;
    let here = &trees[i];
    ensure!(here.git, crate::advice::no_checkout(root));
    let project = trees.iter().filter(|t| t.git && t.project == here.project);
    let all = project.map(|t| (t.root.clone(), t.branch.clone()));
    Ok((here.root.clone(), all.collect()))
}

fn status(root: &Path, as_json: bool) -> Result<()> {
    let (here, trees) = project(root)?;
    let (_, changes) = pulls::look(&here, &trees)?;
    if as_json {
        let rows = trees.iter().map(|(root, branch)| {
            json!({
                "worktree": root.to_string_lossy(),
                "branch": branch,
                "pull_request": changes.get(root),
            })
        });
        println!("{}", json!(rows.collect::<Vec<_>>()));
        return Ok(());
    }
    for (root, branch) in &trees {
        let branch = crate::sessions::clean(branch);
        let Some(change) = changes.get(root) else {
            println!("{branch}  no pull request");
            continue;
        };
        println!("{branch}  #{}  {}", change.number, change.title);
        println!("  {}", change.summary());
        for check in &change.checks.failing {
            println!("  failing: {}  {}", check.name, check.url);
        }
        println!("  {}", change.url);
    }
    Ok(())
}

fn target(root: &Path, text: Option<&String>) -> Result<(Client, u64)> {
    let Some(text) = text else {
        let (here, trees) = project(root)?;
        let own: Vec<_> = trees.into_iter().filter(|(r, _)| *r == here).collect();
        let (client, mut changes) = pulls::look(&here, &own)?;
        let change = changes
            .remove(&here)
            .ok_or_else(|| anyhow!("No pull request for the branch {}", own[0].1))?;
        return Ok((client.at(&change.repo), change.number));
    };
    match Reference::parse(text).map_err(anyhow::Error::msg)? {
        Reference::Number(n) | Reference::Pull(n) => {
            Ok((crate::forge::client(root).and_then(Client::settle)?, n))
        }
        Reference::Address(link) if link.what == What::Pull => {
            let (Some(repo), Some(number)) = (link.repo, link.number) else {
                bail!("Not the address of a pull request");
            };
            let client = Client {
                repo,
                explicit: true,
                programs: Default::default(),
            };
            Ok((client, number))
        }
        Reference::Address(_) => bail!("Not the address of a pull request"),
    }
}

struct Watch {
    until: Until,
    timeout: Option<Duration>,
    after: Option<String>,
    as_json: bool,
}

/// Time between looks: while checks run or right after news, and at most.
const LEAST: Duration = Duration::from_secs(20);
const MOST: Duration = Duration::from_secs(120);

impl Watch {
    fn run(
        &self,
        client: &Client,
        number: u64,
        out: &mut impl Write,
        elapsed: impl Fn() -> Duration,
        mut pause: impl FnMut(Duration),
    ) -> Result<()> {
        let given = match self.after.as_deref() {
            None | Some("now" | "start") => None,
            Some(text) => Some(Cursor::decode(text).context("--after has a damaged cursor")?),
        };
        // The first look only needs old comments to report them.
        let mut since = match (&given, self.after.as_deref()) {
            (Some(cursor), _) => cursor.since(),
            (None, Some("start")) => 0,
            _ => clock::now().saturating_sub(watch::LOOK_BACK),
        };
        let mut cursor = given;
        let mut events: Vec<Event> = vec![];
        let mut incomplete = false;
        let mut idle = LEAST;
        loop {
            let mut wait = None;
            match client.conversation(number, since) {
                Ok(snapshot) => {
                    let now = clock::now();
                    let before = cursor.take().unwrap_or_else(|| {
                        let start = match self.after.as_deref() {
                            Some("now") => Start::Now,
                            Some("start") => Start::Beginning,
                            _ => Start::Present,
                        };
                        Cursor::start(start, &snapshot, now)
                    });
                    ensure!(
                        before.belongs_to(&snapshot.change),
                        "The cursor belongs to another pull request"
                    );
                    let (news, next) = watch::step(&before, &snapshot, now);
                    since = next.since();
                    cursor = Some(next);
                    incomplete |= snapshot.incomplete;
                    let ended = news.iter().any(|e| e.ends(self.until));
                    let quiet = news.is_empty() && snapshot.change.checks.pending == 0;
                    idle = if quiet { (idle * 2).min(MOST) } else { LEAST };
                    events.extend(news);
                    // Nothing more can happen to one that is closed.
                    if ended || !snapshot.change.state.is_open() {
                        return self.print(out, &events, cursor.as_ref(), incomplete, false);
                    }
                }
                Err(Problem::Network { .. }) if cursor.is_some() => {
                    idle = (idle * 2).min(MOST);
                }
                Err(problem) => {
                    // What was seen is not lost with the error.
                    if cursor.is_some() {
                        self.print(out, &events, cursor.as_ref(), incomplete, false)?;
                    }
                    return Err(problem.into());
                }
            }
            if let Some(timeout) = self.timeout {
                let left = timeout.saturating_sub(elapsed());
                if left.is_zero() {
                    return self.print(out, &events, cursor.as_ref(), incomplete, true);
                }
                wait = Some(left);
            }
            pause(wait.map_or(idle, |left| left.min(idle)));
        }
    }

    fn print(
        &self,
        out: &mut impl Write,
        events: &[Event],
        cursor: Option<&Cursor>,
        incomplete: bool,
        timed_out: bool,
    ) -> Result<()> {
        let cursor = cursor.map(Cursor::encode);
        if self.as_json {
            for event in events {
                writeln!(out, "{}", event.json())?;
            }
            let end = json!({
                "event": "end",
                "cursor": cursor,
                "timed_out": timed_out,
                "older_comments_missing": incomplete,
            });
            writeln!(out, "{end}")?;
        } else {
            for event in events {
                writeln!(out, "{}", event.text())?;
            }
            if incomplete {
                writeln!(out, "Older comments are left out")?;
            }
            if timed_out {
                writeln!(out, "Timed out")?;
            }
            if let Some(cursor) = cursor {
                writeln!(out, "cursor  {cursor}")?;
            }
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
