//! Read a pull request in full.
use super::target;
use crate::{forge::requests, registry, tasks::Options};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::Path,
};
use subline_forge::{
    Programs, Pull,
    change::{Outcome, Query, Role},
    clock,
    issue::Which,
    pull::{Gate, Job, Remark, duration},
};

pub const WORDS: [&str; 5] = ["view", "checks", "log", "diff", "list"];

pub fn run(word: &str, root: &Path, mut options: Options, as_json: bool) -> Result<()> {
    if word == "list" {
        return list(root, options, as_json);
    }
    let job = if word == "log" {
        options.take("--job")?
    } else {
        None
    };
    let all = word == "log" && options.flag("--all");
    super::super::no_flags(&options)?;
    ensure!(options.0.len() <= 1, "expected one pull request");
    let (client, number) = target(root, options.0.first())?;
    if word == "diff" {
        let bytes = client.diff(number)?;
        if as_json {
            let diff = String::from_utf8_lossy(&bytes);
            println!("{}", json!({"number": number, "untrusted_text": diff}));
        } else {
            // Exact bytes, so that git apply can read them.
            io::stdout().lock().write_all(&bytes)?;
        }
        return Ok(());
    }
    let pull = client.pull(number)?;
    match word {
        "view" if as_json => println!("{}", mark(serde_json::to_value(&pull)?)),
        "view" => view(&pull),
        "checks" if as_json => {
            let rows = json!({"checks": pull.jobs, "left_out": pull.more_jobs,
                "head": pull.change.head});
            println!("{rows}");
        }
        "checks" => checks(&pull, true),
        _ => {
            let job = choose(&pull, job.as_deref())?;
            let handle = job.handle.as_ref().filter(|_| job.has_log());
            let handle = handle.with_context(|| match &job.handle {
                Some(_) => format!("{} is {}. A log appears when it ends", job.name, job.word),
                None => format!("{} has no log here. See {}", job.name, job.url),
            })?;
            let log = client.log(handle)?;
            let range = if all {
                0..log.lines.len()
            } else {
                log.excerpt()
            };
            if as_json {
                println!(
                    "{}",
                    json!({"job": job.name, "id": job.id, "first_line": range.start + 1,
                        "lines": log.lines.len(), "failure": log.failure.map(|f| f + 1),
                        "beginning_missing": log.cut,
                        "untrusted_text": log.lines[range].join("\n")})
                );
                return Ok(());
            }
            println!("{}  {}", job.name, job.word);
            if log.cut && range.start == 0 {
                println!("The beginning is only on the web page");
            }
            if range.len() < log.lines.len() {
                let (from, to) = (range.start + 1, range.end);
                let whole = log.lines.len();
                println!("Lines {from} to {to} of {whole}. --all prints the others too");
            }
            for line in &log.lines[range] {
                println!("  | {line}");
            }
        }
    }
    Ok(())
}

/// The names of the fields tell which texts other people wrote.
fn mark(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let fields = map.into_iter().map(|(key, value)| match key.as_str() {
                "body" => ("untrusted_text".to_owned(), value),
                "code" => ("untrusted_code".to_owned(), value),
                _ => (key, mark(value)),
            });
            Value::Object(fields.collect())
        }
        Value::Array(all) => all.into_iter().map(mark).collect(),
        other => other,
    }
}

pub fn choose<'a>(pull: &'a Pull, name: Option<&str>) -> Result<&'a Job> {
    if let Some(name) = name {
        return pull.job(name).map_err(anyhow::Error::msg);
    }
    let mut failed = pull.jobs.iter().filter(|j| j.outcome == Outcome::Failed);
    let first = failed.next();
    let first = first.ok_or_else(|| anyhow!("No check failed. Name one with --job"))?;
    if failed.next().is_some() {
        eprintln!("Several checks failed. This is the first. Name another with --job");
    }
    Ok(first)
}

fn quote(text: &str, indent: &str) {
    for line in text.lines() {
        println!("{indent}| {line}");
    }
}

fn checks(pull: &Pull, steps: bool) {
    let now = clock::now();
    println!("Checks  {}", pull.change.checks.describe());
    for job in &pull.jobs {
        let symbol = match job.outcome {
            Outcome::Failed => "×",
            Outcome::Pending => "•",
            Outcome::Passed => "✓",
        };
        let took = job.took(now).map(|t| format!("  {}", duration(t)));
        let required = if job.required { "  required" } else { "" };
        println!(
            "  {symbol} {}  {}{}{required}  ({})",
            job.name,
            job.word,
            took.unwrap_or_default(),
            job.id
        );
        for step in job.steps.iter().filter(|_| steps) {
            if step.outcome != Outcome::Passed {
                println!("      {}  {}", step.name, step.word);
            }
        }
    }
    if pull.more_jobs > 0 {
        println!("  and {} more on the web page", pull.more_jobs);
    }
}

fn remark(remark: &Remark, indent: &str) {
    let age = clock::age(remark.at, clock::now());
    let verdict = remark.verdict.map(|v| format!("  {}", v.word()));
    let verdict = verdict.unwrap_or_default();
    println!("{indent}@{}  {age}{verdict}", remark.author);
    quote(&remark.body, &format!("{indent}  "));
}

fn view(pull: &Pull) {
    let change = &pull.change;
    println!("#{}  {}", change.number, change.title);
    let (state, author) = (change.state.word(), &change.author);
    println!(
        "{state}, by {author}, {} into {}",
        change.branch, change.base
    );
    println!("{}\n", change.url);
    quote(&pull.body, "  ");
    println!();
    checks(pull, false);
    if change.state.is_open() {
        println!("Review  {}", change.review.word());
        match pull.merge.gate {
            Gate::Open => println!("Merge   nothing is missing"),
            Gate::Unknown => println!("Merge   the service is still checking"),
            Gate::Shut => {
                println!("Merge   waits for");
                pull.merge.needs.iter().for_each(|n| println!("  - {n}"));
            }
        }
        if pull.merge.waiting {
            println!("        and then goes ahead by itself");
        }
    }
    if pull.more_threads {
        println!("Older threads are left out");
    }
    for thread in &pull.threads {
        let state = match (thread.resolved, thread.outdated) {
            (true, _) => "resolved",
            (false, true) => "open, the code has changed since",
            _ => "open",
        };
        let path = thread.path.as_deref().unwrap_or("the whole pull request");
        let line = thread.line.map(|l| format!(":{l}")).unwrap_or_default();
        println!("\nThread {}  {path}{line}  {state}", thread.id);
        quote(&thread.code.join("\n"), "  ");
        for said in &thread.remarks {
            remark(said, "  ");
        }
    }
    if pull.more_remarks {
        println!("\nOlder comments are left out");
    }
    for said in &pull.remarks {
        println!();
        remark(said, "");
    }
}

fn list(root: &Path, mut options: Options, as_json: bool) -> Result<()> {
    let role = match (options.flag("--mine"), options.flag("--to-review")) {
        (false, false) => Role::Any,
        (true, false) => Role::Author,
        (false, true) => Role::Reviewer,
        _ => bail!("use either --mine or --to-review"),
    };
    let everywhere = options.flag("--everywhere");
    let limit = options.take("--limit")?.map(|l| l.parse()).transpose();
    let limit = limit.context("expected a number for --limit")?;
    let limit = limit.unwrap_or(Query::default().limit);
    ensure!((1..=100).contains(&limit), "use a --limit of 1 to 100");
    let which = match options.take("--state")?.as_deref() {
        None | Some("open") => Which::Open,
        Some("closed") => Which::Closed,
        Some("all") => Which::All,
        Some(_) => return Err(super::super::invalid()),
    };
    super::super::no_flags(&options)?;
    let query = Query {
        which,
        role,
        words: options.0.join(" "),
        limit,
    };
    let roots = if everywhere {
        let projects = crate::projects::registered(&registry::read()?);
        let mut roots: Vec<_> = projects.into_iter().filter(|t| t.git).collect();
        roots.dedup_by(|a, b| a.project == b.project);
        roots.into_iter().map(|t| t.root).collect()
    } else {
        vec![root.to_owned()]
    };
    let (rows, problems) = requests::list(&roots, &query, &Programs::default());
    if as_json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(address, change)| json!({"host": address.repo.host, "pull_request": change}))
            .collect();
        let missing: Vec<_> = problems
            .iter()
            .map(|(name, p)| json!({"where": name, "problem": p.message()}))
            .collect();
        println!("{}", json!({"pull_requests": rows, "unread": missing}));
    } else {
        for (address, change) in &rows {
            let (path, sign) = (&address.repo.path, address.short());
            println!("{path}{sign}  {}", change.title);
            println!("  {}, by {}", change.summary(), change.author);
        }
        if rows.is_empty() && problems.is_empty() {
            println!("No pull requests match");
        }
        for (name, problem) in &problems {
            eprintln!("{name}: {}", problem.message());
        }
    }
    ensure!(
        !rows.is_empty() || problems.is_empty(),
        "nothing could be read"
    );
    Ok(())
}
