//! One pull request with its checks, threads and what a merge needs, and
//! lists of them.
use super::{
    PULL, check_id, check_name, count, list as nodes, newest, outcome, quote, read_pull, string,
    time,
};
use crate::{
    Client, Problem,
    change::{Change, Outcome, Query, Review, Role, State},
    issue::Which,
    pull::{Fate, Gate, Handle, Job, Merge, Method, Pull, Remark, Rights, Step, Thread},
    run, text,
};
use serde_json::Value;

fn yes(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool) == Some(true)
}

fn body(value: &Value) -> String {
    text::block(value.get("body").and_then(Value::as_str).unwrap_or(""))
}

fn fields(client: &Client, number: u64) -> String {
    let host = &client.repo.host;
    // Servers of an organisation can be too old for the queue, and an unknown
    // field fails the whole request.
    let queue = if host == "github.com" || host.ends_with(".ghe.com") {
        "isMergeQueueEnabled isInMergeQueue"
    } else {
        ""
    };
    format!(
        "...P id locked body additions deletions changedFiles mergeStateStatus viewerCanUpdate \
         viewerCanClose viewerCanReopen viewerCanEnableAutoMerge autoMergeRequest{{mergeMethod}} \
         {queue} \
         comments(last:100){{pageInfo{{hasPreviousPage}} \
         nodes{{id url body createdAt author{{login}}}}}} \
         reviews(last:100){{pageInfo{{hasPreviousPage}} \
         nodes{{id url body state submittedAt author{{login}}}}}} \
         talks:reviewThreads(last:100){{pageInfo{{hasPreviousPage}} \
         nodes{{id isResolved isOutdated path line originalLine startLine originalStartLine \
         viewerCanReply viewerCanResolve viewerCanUnresolve resolvedBy{{login}} \
         first:comments(first:1){{nodes{{diffHunk}}}} \
         comments(last:30){{totalCount nodes{{id url body createdAt author{{login}}}}}}}}}} \
         jobs:statusCheckRollup{{contexts(first:100){{totalCount nodes{{__typename \
         ...on CheckRun{{databaseId name status conclusion detailsUrl startedAt completedAt \
         isRequired(pullRequestNumber:{number}) \
         steps(first:60){{totalCount nodes{{name status conclusion startedAt completedAt}}}} \
         checkSuite{{app{{slug}} workflowRun{{databaseId event workflow{{name}}}}}}}} \
         ...on StatusContext{{context state description targetUrl createdAt \
         isRequired(pullRequestNumber:{number})}}}}}}}}"
    )
}

pub fn read(client: &Client, number: u64) -> Result<Pull, Problem> {
    let query = format!(
        "query{{viewer{{login}} {}{{mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed \
         viewerDefaultMergeMethod deleteBranchOnMerge autoMergeAllowed viewerPermission isArchived \
         pullRequest(number:{number}){{{}}}}}}} {PULL}",
        client.repository(),
        fields(client, number)
    );
    let answer = client.graphql(query)?;
    let repo = answer
        .pointer("/data/repository")
        .filter(|r| !r.is_null())
        .ok_or_else(|| client.denied(&answer))?;
    let missing = || Problem::NotFound(format!("{}#{number}", client.repo.path));
    let node = repo
        .get("pullRequest")
        .filter(|n| !n.is_null())
        .ok_or_else(missing)?;
    let change = read_pull(node).ok_or_else(missing)?;
    let contexts = nodes(node, "/jobs/contexts/nodes");
    let jobs: Vec<_> = newest(contexts)
        .into_iter()
        .map(|n| job(client, n))
        .collect();
    let open = change.state.is_open();
    let may = writes(repo);
    let archived = yes(repo, "/isArchived");
    let mut remarks: Vec<_> = nodes(node, "/comments/nodes")
        .iter()
        .chain(nodes(node, "/reviews/nodes"))
        .filter_map(remark)
        .collect();
    remarks.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    Ok(Pull {
        viewer: string(&answer, "/data/viewer/login"),
        node: string(node, "/id"),
        body: body(node),
        added: node.get("additions").and_then(Value::as_u64),
        removed: node.get("deletions").and_then(Value::as_u64),
        files: node.get("changedFiles").and_then(Value::as_u64),
        more_jobs: count(node, "/jobs/contexts/totalCount").saturating_sub(contexts.len() as u64),
        more_threads: yes(node, "/talks/pageInfo/hasPreviousPage"),
        more_remarks: yes(node, "/comments/pageInfo/hasPreviousPage")
            || yes(node, "/reviews/pageInfo/hasPreviousPage"),
        threads: nodes(node, "/talks/nodes").iter().map(thread).collect(),
        remarks,
        merge: merge(repo, node, &change, &jobs),
        rights: Rights {
            comment: !archived && (may || !yes(node, "/locked")),
            rerun: may,
            ready: change.state == State::Draft && yes(node, "/viewerCanUpdate"),
            close: open && yes(node, "/viewerCanClose"),
            reopen: change.state == State::Closed && yes(node, "/viewerCanReopen"),
        },
        jobs,
        change,
    })
}

fn word(node: &Value) -> String {
    let conclusion = string(node, "/conclusion");
    let words = [conclusion, string(node, "/status"), string(node, "/state")];
    let word = words.into_iter().find(|w| !w.is_empty());
    word.unwrap_or_default().to_lowercase().replace('_', " ")
}

fn job(client: &Client, node: &Value) -> Job {
    let run = node.get("name").is_some();
    let actions = string(node, "/checkSuite/app/slug") == "github-actions";
    let steps = nodes(node, "/steps/nodes").iter().map(|step| {
        // A step has the states of a check run and no type of its own.
        let mut typed = step.clone();
        typed["__typename"] = "CheckRun".into();
        Step {
            name: string(step, "/name"),
            outcome: outcome(&typed),
            word: word(step),
            started: time(step, "/startedAt"),
            ended: time(step, "/completedAt"),
        }
    });
    let place = if run { "/detailsUrl" } else { "/targetUrl" };
    Job {
        id: check_id(node),
        name: check_name(node),
        url: text::address(&string(node, place)),
        outcome: outcome(node),
        word: word(node),
        required: yes(node, "/isRequired"),
        started: time(node, "/startedAt"),
        ended: time(node, "/completedAt"),
        more_steps: count(node, "/steps/totalCount")
            .saturating_sub(nodes(node, "/steps/nodes").len() as u64),
        steps: steps.collect(),
        handle: (run && actions).then(|| Handle {
            repo: client.repo.path.clone(),
            job: count(node, "/databaseId"),
            run: node
                .pointer("/checkSuite/workflowRun/databaseId")
                .and_then(Value::as_u64),
        }),
    }
}

/// A comment, or a review that says something by itself.
fn remark(value: &Value) -> Option<Remark> {
    let verdict = match value.get("state").and_then(Value::as_str) {
        Some("APPROVED") => Some(Review::Approved),
        Some("CHANGES_REQUESTED") => Some(Review::ChangesRequested),
        _ => None,
    };
    let body = body(value);
    let review = value.get("state").is_some();
    if review && verdict.is_none() && body.is_empty() {
        return None;
    }
    Some(Remark {
        id: string(value, "/id"),
        author: string(value, "/author/login"),
        body,
        url: text::address(&string(value, "/url")),
        // A review that is not submitted yet is only visible to its author.
        at: time(value, "/createdAt").or_else(|| time(value, "/submittedAt"))?,
        verdict,
    })
}

/// Lines of the hunk to show above the one a thread is about.
const ABOVE: u64 = 3;
const MOST: u64 = 12;

fn thread(node: &Value) -> Thread {
    let number = |path: &str| node.pointer(path).and_then(Value::as_u64);
    let line = number("/line").or_else(|| number("/originalLine"));
    let start = number("/startLine").or_else(|| number("/originalStartLine"));
    let about = match (start, line) {
        (Some(start), Some(line)) => line.saturating_sub(start),
        _ => 0,
    };
    let keep = (about + 1 + ABOVE).min(MOST) as usize;
    let hunk = nodes(node, "/first/nodes").first();
    let hunk = hunk.and_then(|c| c.get("diffHunk")).and_then(Value::as_str);
    // The hunk ends at the line the first comment is about.
    let hunk = text::block(hunk.unwrap_or(""));
    let code: Vec<_> = hunk.lines().filter(|l| !l.starts_with("@@")).collect();
    let resolved = yes(node, "/isResolved");
    let remarks = nodes(node, "/comments/nodes");
    let can = if resolved {
        "/viewerCanUnresolve"
    } else {
        "/viewerCanResolve"
    };
    Thread {
        id: string(node, "/id"),
        path: Some(string(node, "/path")).filter(|p| !p.is_empty()),
        // One about a whole file has no line, and its hunk says nothing.
        code: match line {
            Some(_) => code[code.len().saturating_sub(keep)..]
                .iter()
                .map(|l| (*l).to_owned())
                .collect(),
            None => vec![],
        },
        line,
        resolved,
        resolved_by: Some(string(node, "/resolvedBy/login")).filter(|n| !n.is_empty()),
        outdated: yes(node, "/isOutdated"),
        can_reply: yes(node, "/viewerCanReply"),
        can_resolve: yes(node, can),
        remarks: remarks.iter().filter_map(remark).collect(),
        hidden: count(node, "/comments/totalCount").saturating_sub(remarks.len() as u64),
    }
}

fn names(jobs: &[Job], outcome: Outcome) -> Vec<&str> {
    let jobs = jobs.iter().filter(|j| j.required && j.outcome == outcome);
    jobs.map(|j| j.name.as_str()).collect()
}

/// Whether the user may change the repository. An archived one takes nothing.
fn writes(repo: &Value) -> bool {
    let permission = string(repo, "/viewerPermission");
    matches!(permission.as_str(), "WRITE" | "MAINTAIN" | "ADMIN") && !yes(repo, "/isArchived")
}

fn merge(repo: &Value, node: &Value, change: &Change, jobs: &[Job]) -> Merge {
    if !change.state.is_open() {
        return Merge::default();
    }
    let status = string(node, "/mergeStateStatus");
    let draft = change.state == State::Draft;
    let mut gate = match status.as_str() {
        "CLEAN" | "HAS_HOOKS" | "UNSTABLE" => Gate::Open,
        "UNKNOWN" | "" => Gate::Unknown,
        _ => Gate::Shut,
    };
    let mut needs = vec![];
    if draft {
        gate = Gate::Shut;
        needs.push("It is a draft. Mark it as ready first".to_owned());
    }
    if change.conflict == Some(true) || status == "DIRTY" {
        gate = Gate::Shut;
        needs.push(format!("Its conflicts with {} resolved", change.base));
    }
    if gate == Gate::Shut {
        if status == "BEHIND" {
            needs.push(format!("The newest commits of {}", change.base));
        }
        match change.review {
            Review::Required => needs.push("An approving review".into()),
            Review::ChangesRequested => {
                needs.push("Another review by the one who requested changes".into())
            }
            Review::None | Review::Approved => {}
        }
        for (outcome, end) in [
            (Outcome::Failed, "to pass, which failed"),
            (Outcome::Pending, "to end"),
        ] {
            let names = names(jobs, outcome);
            if !names.is_empty() {
                needs.push(format!("{} {end}", names.join(", ")));
            }
        }
        if status == "BLOCKED" && change.unresolved > 0 {
            let threads = match change.unresolved {
                1 => "the open thread".into(),
                n => format!("the {n} open threads"),
            };
            needs.push(format!(
                "Perhaps {threads} resolved, if the repository asks for that"
            ));
        }
        if needs.is_empty() {
            needs.push("A rule of the repository. The page on GitHub names it".into());
        }
    }
    let may = writes(repo);
    let usual = match string(repo, "/viewerDefaultMergeMethod").as_str() {
        "SQUASH" => Method::Squash,
        "REBASE" => Method::Rebase,
        _ => Method::Merge,
    };
    let mut methods: Vec<_> = [
        (Method::Merge, "/mergeCommitAllowed"),
        (Method::Squash, "/squashMergeAllowed"),
        (Method::Rebase, "/rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(_, allowed)| may && yes(repo, allowed))
    .map(|(method, _)| method)
    .collect();
    methods.sort_by_key(|m| *m != usual);
    Merge {
        gate,
        needs,
        methods,
        // GitHub has no such choice for a single merge.
        // The setting does not reach into a fork.
        branch: if yes(repo, "/deleteBranchOnMerge") && change.source.as_ref() == Some(&change.repo)
        {
            Fate::Deleted
        } else {
            Fate::Stays
        },
        auto: yes(repo, "/autoMergeAllowed") && yes(node, "/viewerCanEnableAutoMerge"),
        waiting: yes(node, "/isInMergeQueue")
            || node.get("autoMergeRequest").is_some_and(|r| !r.is_null()),
        queue: yes(node, "/isMergeQueueEnabled"),
        queued: yes(node, "/isInMergeQueue"),
    }
}

pub fn list(client: &Client, repos: &[String], query: &Query) -> Result<Vec<Change>, Problem> {
    let mut words = vec!["is:pr".to_owned(), "archived:false".into()];
    words.extend(repos.iter().map(|r| format!("repo:{r}")));
    words.extend(match query.which {
        Which::Open => Some("is:open".into()),
        Which::Closed => Some("is:closed".into()),
        Which::All => None,
    });
    words.extend(match query.role {
        Role::Any => None,
        Role::Author => Some("author:@me".into()),
        Role::Reviewer => Some("review-requested:@me".into()),
    });
    words.push("sort:updated-desc".into());
    words.push(query.words.clone());
    let query = format!(
        "query{{search(type:ISSUE,first:{},query:{}){{nodes{{...P}}}}}} {PULL}",
        query.limit.min(100),
        quote(words.join(" ").trim())
    );
    let answer = client.graphql(query)?;
    if answer.pointer("/data/search").is_none_or(Value::is_null) {
        return Err(client.denied(&answer));
    }
    let found = nodes(&answer, "/data/search/nodes").iter();
    Ok(found.filter_map(read_pull).collect())
}

pub fn diff(client: &Client, number: u64) -> Result<Vec<u8>, Problem> {
    let mut args = client.api(&format!("repos/{}/pulls/{number}", client.repo.path));
    args.extend([
        "--header".into(),
        "Accept: application/vnd.github.v3.diff".into(),
    ]);
    match client.raw(&args, run::REQUEST, false) {
        Ok(output) => Ok(output.stdout),
        // The service sends no diff above 300 files or 20,000 lines.
        Err(Problem::Other(text)) if text.contains("406") || text.contains("too much data") => {
            Err(Problem::Other(
                "The service sends no diff of this size. Create a worktree from the pull \
                 request to read it"
                    .into(),
            ))
        }
        Err(problem) => Err(problem),
    }
}

pub fn default_branch(client: &Client) -> Result<String, Problem> {
    let query = format!(
        "query{{{}{{defaultBranchRef{{name}}}}}}",
        client.repository()
    );
    let answer = client.graphql(query)?;
    match string(&answer, "/data/repository/defaultBranchRef/name") {
        name if name.is_empty() => Err(client.denied(&answer)),
        name => Ok(name),
    }
}
