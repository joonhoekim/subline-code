//! Past conversations of all agents for scripts and for agents.
use super::Command;
use crate::{
    pages::short,
    past::{
        self, WORDS,
        files::Roots,
        price::Prices,
        query::{self, Filter, Found, Hit, Sum},
        scan::Who,
        state::{By, arrange, days_ago, total, unpriced},
        store::{self, Store},
        update::{self, Outcome, Progress, TEXT},
    },
    settings::Preferences,
    transcript::{
        Kind,
        entries::{self, Body, Entry},
        excerpt,
    },
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::atomic::Ordering,
    thread,
    time::Duration,
};

pub(super) const COMMAND: Command = Command {
    usage: "slc conversations search [--all-projects] [--json] WORD...\nslc conversations read RECORD [--at N]\nslc conversations tokens [--all-projects] [--json] [--by day|project|agent|model]\nslc conversations prices\nslc conversations clear",
    notes: "conversations finds words in the conversations agents had on this machine and counts their tokens. See slc conversations --help.",
    own_help: true,
    claims: |args| args[0] == "conversations",
    run,
};

const HELP: &str = "Usage: slc conversations search [OPTIONS] [--] WORD...
       slc conversations read RECORD [--at N] [--turns N]
       slc conversations tokens [--by day|project|agent|model] [OPTIONS]
       slc conversations prices
       slc conversations clear

Past conversations of Claude Code, Codex, Gemini CLI and OpenCode on this machine.

search  Messages of the user or an agent that have all of the words, newest first,
        in the conversations of the project it runs in.
        A word also finds longer ones that start with it. Quote words that belong
        together: slc conversations search '\"file lock\" daemon'. Without words it
        lists conversations. Each match names the record and the place in it.
read    Print the messages of a record that search named, with the tools between
        them as one line each. It starts at a place, or shows the last turns.
tokens  Tokens and their cost by list prices, by day unless told otherwise, in the
        conversations of the project it runs in. A
        request that several records repeat counts once. A model without a price is
        named and adds nothing to the cost.
prices  Print the prices as JSON, in dollars for a million tokens. Entries in
        slc/prices.json of the configuration folder replace those of the same model.
clear   Delete the index. The next search builds it again from the records.

Options for search and tokens:
  --all-projects  The conversations of every project
  --project DIR   Those in this checkout and its worktrees
  --agent AGENT   claude, codex, gemini or opencode
  --since WHEN    From a day such as 2026-12-01, or for the last days such as 7d
  --until DAY     Up to and including a day
  --json          Print JSON with all fields
  --limit N       At most so many matches of a search, 20 unless told otherwise,
                  up to 1000
Options for read:
  --at N          The place that search printed after @
  --turns N       At most so many turns of the user, 3 unless told otherwise

The first use reads every record, which can take a while. Later ones read what is
new. The index stays in a private folder on this machine and nothing is sent.";

fn run(args: &[OsString]) -> Result<()> {
    let mut options = super::words(&args[1..])
        .map_err(|_| anyhow!("Expected text, see slc conversations --help"))?;
    let plain = options.0.iter().position(|w| w == "--");
    let mut rest = plain.map_or(vec![], |i| options.0.split_off(i));
    if options.flag("--help") || options.flag("-h") {
        println!("{HELP}");
        return Ok(());
    }
    ensure!(!options.0.is_empty(), "{HELP}");
    let command = options.0.remove(0);
    let json = options.flag("--json");
    let limit = options.take("--limit")?;
    let by = options.take("--by")?;
    if command == "read" {
        ensure!(
            limit.is_none() && by.is_none() && !json,
            "Unexpected arguments, see slc conversations --help"
        );
        return read(options, rest);
    }
    let everywhere = options.flag("--all-projects");
    let scoped = matches!(&*command, "search" | "tokens");
    let mut filter = filter(&mut options)?;
    ensure!(
        !everywhere || scoped && filter.project.is_none(),
        "--all-projects is for search and tokens, without --project"
    );
    if scoped && !everywhere && filter.project.is_none() {
        // What was said and done elsewhere is not for every agent that asks.
        let here = std::env::current_dir().context("Cannot tell which project this is")?;
        filter.project = Some(query::project(&here));
    }
    if let Some(unknown) = options.0.iter().find(|w| w.starts_with('-') && w.len() > 1) {
        bail!("Unknown option {unknown}, see slc conversations --help");
    }
    let mut words = options.0;
    words.extend(rest.drain(..).skip(1));
    match command.as_str() {
        "search" if by.is_none() => {
            let limit = limit.map_or(Ok(20), |n| n.parse::<usize>());
            let limit = limit.ok().filter(|n| (1..=1000).contains(n));
            let limit = limit.context("--limit takes a number from 1 to 1000")?;
            search(&words, &filter, limit, json)
        }
        "tokens" if limit.is_none() && words.is_empty() => {
            let by = by.map_or(Some(By::Day), |by| By::named(&by));
            tokens(
                by.context("--by takes day, project, agent or model")?,
                &filter,
                json,
            )
        }
        "prices" if words.is_empty() => {
            let prices = Prices::load().map_err(anyhow::Error::msg)?;
            print(&(serde_json::to_string_pretty(&prices)? + "\n"))
        }
        "clear" if words.is_empty() => {
            let freed = store::clear(&past::dir()?)?;
            print(&match freed {
                0 => "There is no index of conversations\n".into(),
                n => format!("Deleted the index of conversations, {}B\n", short(n)),
            })
        }
        _ => bail!("Unexpected arguments, see slc conversations --help"),
    }
}

/// Print a part of one record.
fn read(mut options: crate::tasks::Options, rest: Vec<String>) -> Result<()> {
    let number = |text: Option<String>, name: &str| {
        let number = text.map(|n| n.trim_start_matches('@').parse::<u64>());
        number
            .transpose()
            .with_context(|| format!("{name} takes a number"))
    };
    let at = number(options.take("--at")?, "--at")?;
    let turns = number(options.take("--turns")?, "--turns")?
        .unwrap_or(3)
        .clamp(1, 1000) as usize;
    let mut names = options.0;
    names.extend(rest.into_iter().skip(1));
    let [name] = &names[..] else {
        bail!("Name one record, see slc conversations --help");
    };
    let path = std::path::absolute(name)?;
    let (path, kind) = Kind::of(None, path.to_str())
        .with_context(|| format!("{name} is not the record of a known agent"))?;
    let part = match at {
        Some(at) => excerpt::from(&path, kind, at, turns),
        None => excerpt::last(&path, kind, turns),
    };
    let (lines, more) = part.with_context(|| format!("Cannot read {name}"))?;
    let entries = entries::build(&lines);
    let asked = |e: &&Entry| matches!(e.body, Body::User(_));
    let count = entries.iter().filter(asked).count();
    let mut text = String::new();
    let mut turn = 0;
    // The wanted turns are at the start after a place, and else at the end.
    let skip = if at.is_some() {
        0
    } else {
        count.saturating_sub(turns)
    };
    let mut cut = more;
    for entry in &entries {
        turn += usize::from(asked(&entry));
        if turn <= skip && skip > 0 {
            continue;
        }
        if at.is_some() && turn > turns {
            cut = true;
            break;
        }
        let place = entry.key.0;
        let line = |text: &str| crate::transcript::layout::plain(&text.replace('\n', " "));
        text += &match &entry.body {
            Body::User(said) => format!("user @{place}\n{}\n\n", plain(said)),
            Body::Answer(said) => format!("agent @{place}\n{}\n\n", plain(said)),
            Body::Tool {
                name,
                summary,
                failed,
                ..
            } => {
                let failed = if *failed { " (failed)" } else { "" };
                format!("tool @{place} {} {}{failed}\n\n", line(name), line(summary))
            }
            Body::Error(error) => format!("error @{place} {}\n\n", line(error)),
            _ => continue,
        };
    }
    if text.is_empty() {
        text = "Nothing said there\n".into();
    } else if at.is_some() && cut {
        text += "The record goes on. Continue with --at and the last place.\n";
    }
    print(&text)
}

/// Text of a record without what could act on the terminal.
fn plain(text: &str) -> String {
    text.lines()
        .map(crate::transcript::layout::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A closed pipe is a reader that has enough.
fn print(text: &str) -> Result<()> {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

fn filter(options: &mut crate::tasks::Options) -> Result<Filter> {
    let project = options.take("--project")?.map(|dir| {
        let found = PathBuf::from(&dir).canonicalize();
        found.with_context(|| format!("Cannot open {dir}"))
    });
    let agent = options
        .take("--agent")?
        .map(|name| Kind::named(&name).context("--agent takes claude, codex, gemini or opencode"));
    let since = options.take("--since")?.map(|when| {
        let days = when.strip_suffix('d').and_then(|n| n.parse().ok());
        match days {
            Some(days) if days > 0 => Ok(days_ago(days)),
            _ => start(&when, 0),
        }
    });
    let until = options.take("--until")?.map(|day| start(&day, 1));
    Ok(Filter {
        agent: agent.transpose()?,
        project: project.transpose()?,
        since: since.transpose()?,
        until: until.transpose()?,
    })
}

/// The start of a local day, or of one after it.
fn start(day: &str, after: i64) -> Result<u64> {
    let date: jiff::civil::Date = day
        .parse()
        .with_context(|| format!("{day} is not a day such as 2026-12-01"))?;
    let date = date.checked_add(jiff::Span::new().days(after))?;
    let zone = jiff::tz::TimeZone::system();
    let time = zone.to_timestamp(date.at(0, 0, 0, 0))?;
    Ok(time.as_millisecond().max(0) as u64)
}

/// The index with everything the records have now.
fn current(words: bool) -> Result<Store> {
    let dir = past::dir()?;
    if !words && store::has_words(&dir) {
        store::clear(&dir)?;
    }
    let progress = Progress::default();
    let terminal = io::stderr().is_terminal();
    thread::scope(|scope| {
        let work = scope.spawn(|| {
            loop {
                match update::update(&dir, words, &Roots::here(), TEXT, &progress)? {
                    Outcome::Done(_) => return Ok(()),
                    Outcome::Stopped | Outcome::Deleted => bail!("The index was deleted meanwhile"),
                    // A window does the same work. Take what it leaves.
                    Outcome::Busy => thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        let mut waited = 0;
        while !work.is_finished() {
            thread::sleep(Duration::from_millis(10));
            waited += 1;
            if terminal && waited % 50 == 0 {
                let percent = progress.percent().unwrap_or(0);
                eprint!("\rReading records {percent}% ");
            }
        }
        if terminal && waited >= 50 {
            eprint!("\r\x1b[K");
        }
        work.join()
            .map_err(|_| anyhow!("Reading the records failed"))?
    })?;
    progress.stop.store(true, Ordering::Relaxed);
    Store::open(&dir, words)
}

fn wanted() -> Result<bool> {
    let saved = Preferences::load().map_err(anyhow::Error::msg)?;
    Ok(saved.on(&WORDS))
}

fn search(words: &[String], filter: &Filter, limit: usize, json: bool) -> Result<()> {
    ensure!(
        wanted()?,
        "Search conversations is off in the settings of slc"
    );
    let query = words.join(" ");
    ensure!(
        query.trim().is_empty() || !query::terms(&query).is_empty(),
        "Give a word with a letter or a digit"
    );
    let found = query::search(&current(true)?, &query, filter, limit)?;
    if json {
        return print(&(serde_json::to_string_pretty(&as_json(&found, filter))? + "\n"));
    }
    let mut text = String::new();
    let clean = crate::sessions::clean;
    let head = |at: usize, time| {
        let c = &found.conversations[at];
        let project = clean(&c.project);
        format!("{}  {}  {project}\n", query::day(time), c.kind.agent())
    };
    for hit in &found.hits {
        let who = if hit.who == Who::User {
            "user"
        } else {
            "agent"
        };
        let place = &found.conversations[hit.conversation].path;
        text += &head(hit.conversation, hit.time);
        let words = clean(&format!("{}{}{}", hit.before, hit.matched, hit.after));
        text += &format!("  {who}: {words}\n");
        text += &format!("  {} @{}\n\n", clean(&place.to_string_lossy()), hit.at);
    }
    if found.hits.is_empty() {
        for (i, c) in found.conversations.iter().enumerate() {
            text += &head(i, c.updated);
            text += &format!("  {}\n", clean(c.title.as_deref().unwrap_or_default()));
            text += &format!("  {}\n\n", clean(&c.path.to_string_lossy()));
        }
    }
    let shown = found
        .hits
        .len()
        .max(found.conversations.len().min(found.total));
    let place = filter.project.as_ref().map_or(String::new(), |project| {
        format!(" in {}", clean(&project.to_string_lossy()))
    });
    text += &match found.total {
        0 => "Nothing found".into(),
        n if n > shown => format!("{shown} of {n}, the newest"),
        n => format!("{n} found"),
    };
    text += &place;
    if !place.is_empty() {
        text += ". --all-projects looks everywhere";
    }
    if found.left_out > 0 {
        text += &format!(". {} older conversations are not searched", found.left_out);
    }
    print(&(text + "\n"))
}

fn as_json(found: &Found, filter: &Filter) -> Value {
    let about = |i: usize| {
        let c = &found.conversations[i];
        json!({"agent": c.kind.agent(), "id": c.id, "record": c.path.to_string_lossy(),
            "folder": c.folder, "project": c.project, "title": c.title, "updated_ms": c.updated})
    };
    let hit = |hit: &Hit| {
        json!({"conversation": about(hit.conversation), "at": hit.at, "time_ms": hit.time,
            "from": if hit.who == Who::User { "user" } else { "agent" },
            "text": format!("{}{}{}", hit.before, hit.matched, hit.after), "match": hit.matched})
    };
    let hits: Vec<_> = found.hits.iter().map(hit).collect();
    let conversations = 0..found.conversations.len();
    let conversations: Vec<_> = conversations.map(about).collect();
    let project = filter.project.as_ref().map(|p| p.to_string_lossy());
    json!({"total": found.total, "project": project, "not_searched": found.left_out, "matches": hits,
        "conversations": conversations})
}

fn tokens(by: By, filter: &Filter, json: bool) -> Result<()> {
    let prices = Prices::load().map_err(anyhow::Error::msg)?;
    let groups = query::tokens(&current(wanted()?)?, filter, &prices)?;
    let (rows, sum, without) = (arrange(&groups, by), total(&groups), unpriced(&groups));
    if json {
        let one = |sum: &Sum| {
            let t = &sum.tokens;
            json!({"requests": sum.requests, "input": t.input, "cache_read": t.cached,
                "cache_write": t.write + t.write_long, "output": t.output,
                "cost_usd": (sum.unpriced < sum.requests).then_some(sum.cost),
                "requests_without_price": sum.unpriced})
        };
        let rows: Vec<_> = rows
            .iter()
            .map(|(name, sum)| {
                let mut row = one(sum);
                row["name"] = name.as_str().into();
                row
            })
            .collect();
        let project = filter.project.as_ref().map(|p| p.to_string_lossy());
        let all = json!({"project": project, "by": by.name().to_lowercase(), "rows": rows, "total": one(&sum),
            "prices_dated": prices.dated, "own_prices_dated": prices.own, "models_without_price": without});
        return print(&(serde_json::to_string_pretty(&all)? + "\n"));
    }
    let mut text = format!(
        "{:>9} {:>7} {:>7} {:>7} {:>11}  {}\n",
        "Requests",
        "Input",
        "Cached",
        "Output",
        "Cost",
        by.name()
    );
    let mut line = |name: &str, sum: &Sum| {
        let t = &sum.tokens;
        text += &format!(
            "{:>9} {:>7} {:>7} {:>7} {:>11}  {}\n",
            short(sum.requests),
            short(t.input + t.write + t.write_long),
            short(t.cached),
            short(t.output),
            crate::pages::dollars(sum),
            crate::sessions::clean(if name.is_empty() { "Unknown" } else { name })
        );
    };
    rows.iter().for_each(|(name, sum)| line(name, sum));
    line("Total", &sum);
    text += &prices.about();
    if !without.is_empty() {
        text += &format!(". No price for {}", without.join(", "));
    }
    if let Some(project) = &filter.project {
        let project = crate::sessions::clean(&project.to_string_lossy());
        text += &format!("\nIn {project}. --all-projects counts everywhere");
    }
    print(&(text + "\n"))
}
