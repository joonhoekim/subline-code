//! GitLab through `glab`.
pub mod pull;
pub mod write;

use crate::{
    Answers, Client, Item, Problem, Reference, Want,
    change::{Change, Check, Checks, Outcome, Review, State},
    github::{count, list, quote, string, time},
    issue::{Comment, Issue, Query, Which},
    link::What,
    text,
    watch::{Post, Snapshot},
};
use serde_json::Value;

/// A value of a query string or a whole path as one part of an address.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out
}

/// The address of something in a project.
pub fn place(path: &str, rest: &str) -> String {
    format!("projects/{}{rest}", encode(path))
}

fn rest(client: &Client, rest: &str) -> Result<Value, Problem> {
    let place = place(&client.repo.path, rest);
    client.ask(&client.api(&place), false)
}

pub fn parent(client: &Client) -> Result<Option<String>, Problem> {
    let project = rest(client, "")?;
    let parent = string(&project, "/forked_from_project/path_with_namespace");
    Ok(Some(parent).filter(|p| !p.is_empty()))
}

pub const PULL: &str = "fragment P on MergeRequest{iid title webUrl state draft author{username} \
sourceBranch targetBranch sourceProject{fullPath} project{fullPath} diffHeadSha conflicts \
detailedMergeStatus approved approvedBy{nodes{username}} \
reviewers{nodes{mergeRequestInteraction{reviewState}}} \
resolvableDiscussionsCount resolvedDiscussionsCount allowCollaboration updatedAt \
headPipeline{id status path finishedAt \
jobs(first:100){nodes{id name status webPath allowFailure finishedAt retried}}}}";

fn outcome(status: &str) -> Outcome {
    match status {
        "SUCCESS" | "SKIPPED" | "MANUAL" => Outcome::Passed,
        "FAILED" | "CANCELED" => Outcome::Failed,
        _ => Outcome::Pending,
    }
}

fn checks(value: &Value, host: &str) -> Checks {
    let pipeline = match value.get("headPipeline") {
        Some(pipeline) if !pipeline.is_null() => pipeline,
        _ => return Checks::default(),
    };
    let link = |path: &str| match path.is_empty() {
        true => String::new(),
        false => text::address(&format!("https://{host}{path}")),
    };
    let mut checks = Checks::default();
    for job in list(pipeline, "/jobs/nodes") {
        let flag = |name| job.get(name).and_then(Value::as_bool) == Some(true);
        if flag("retried") {
            continue;
        }
        checks.total += 1;
        match outcome(&string(job, "/status")) {
            Outcome::Pending => checks.pending += 1,
            Outcome::Failed if !flag("allowFailure") => checks.failing.push(Check {
                id: string(job, "/id"),
                name: string(job, "/name"),
                url: link(&string(job, "/webPath")),
            }),
            _ => {}
        }
    }
    let whole = outcome(&string(pipeline, "/status"));
    if whole == Outcome::Failed && checks.failing.is_empty() {
        // A pipeline can fail before it has a job.
        checks.failing.push(Check {
            id: string(pipeline, "/id"),
            name: "pipeline".into(),
            url: link(&string(pipeline, "/path")),
        });
    }
    checks.total = checks.total.max(1);
    if whole == Outcome::Pending {
        checks.pending = checks.pending.max(1);
    } else {
        // Jobs that nobody started yet hold nothing up once it has ended.
        checks.pending = 0;
    }
    checks.ended = time(pipeline, "/finishedAt");
    checks.outcome = Some(match whole {
        Outcome::Pending if !checks.failing.is_empty() => Outcome::Failed,
        _ => whole,
    });
    checks
}

fn read_pull(value: &Value, host: &str) -> Option<Change> {
    let number = value.get("iid")?.as_str()?.parse().ok()?;
    let flag = |name: &str| value.get(name).and_then(Value::as_bool) == Some(true);
    let state = match value.get("state")?.as_str()? {
        "merged" => State::Merged,
        "closed" => State::Closed,
        _ if flag("draft") => State::Draft,
        _ => State::Open,
    };
    let status = string(value, "/detailedMergeStatus");
    let reviews = list(value, "/reviewers/nodes");
    let refused = reviews
        .iter()
        .any(|r| string(r, "/mergeRequestInteraction/reviewState") == "REQUESTED_CHANGES");
    let source = string(value, "/sourceProject/fullPath");
    let repo = string(value, "/project/fullPath");
    Some(Change {
        number,
        title: string(value, "/title"),
        url: text::address(&string(value, "/webUrl")),
        author: string(value, "/author/username"),
        state,
        branch: string(value, "/sourceBranch"),
        base: string(value, "/targetBranch"),
        head: string(value, "/diffHeadSha"),
        checks: checks(value, host),
        review: if refused || status == "REQUESTED_CHANGES" {
            Review::ChangesRequested
        } else if status == "NOT_APPROVED" {
            Review::Required
        } else if flag("approved") && !list(value, "/approvedBy/nodes").is_empty() {
            // Where no approval is needed, every request counts as approved.
            Review::Approved
        } else {
            Review::None
        },
        unresolved: count(value, "/resolvableDiscussionsCount")
            .saturating_sub(count(value, "/resolvedDiscussionsCount")) as u32,
        conflict: match status.as_str() {
            "CHECKING" | "UNCHECKED" | "PREPARING" => None,
            _ => Some(flag("conflicts")),
        },
        editable: source == repo || flag("allowCollaboration"),
        source: Some(source).filter(|s| !s.is_empty()),
        repo,
        updated: time(value, "/updatedAt").unwrap_or(0),
    })
}

/// The service limits how much one query may ask for. Forty requests with
/// their jobs stay well below it.
const BATCH: usize = 40;

/// The newest requests that `filter` selects in one project.
fn select(client: &Client, path: &str, filter: &str) -> Result<Vec<Change>, Problem> {
    let client = client.at(path);
    let query = format!(
        "query{{project(fullPath:{}){{mergeRequests({filter},first:{BATCH},sort:UPDATED_DESC)\
         {{nodes{{...P}}}}}}}} {PULL}",
        quote(path)
    );
    let answer = client.graphql(query)?;
    if answer.pointer("/data/project").is_none_or(Value::is_null) {
        return Err(client.denied(&answer));
    }
    let nodes = list(&answer, "/data/project/mergeRequests/nodes");
    let host = &client.repo.host;
    Ok(nodes.iter().filter_map(|n| read_pull(n, host)).collect())
}

fn quoted(names: &[&str]) -> String {
    let names: Vec<_> = names.iter().map(|n| quote(n)).collect();
    names.join(",")
}

pub fn changes(client: &Client, wants: &[Want]) -> Result<Answers, Problem> {
    let client = client.clone().settle()?;
    let mut answers = Answers {
        changes: vec![vec![]; wants.len()],
        ..Answers::default()
    };
    let branches: Vec<&str> = wants
        .iter()
        .filter_map(|want| match want {
            Want::Branch(name) => Some(name.as_str()),
            Want::Number { .. } => None,
        })
        .collect();
    let mut projects: Vec<(&str, Vec<String>)> = vec![];
    for want in wants {
        if let Want::Number { repo, number } = want {
            match projects.iter_mut().find(|(r, _)| r == repo) {
                Some((_, numbers)) => numbers.push(number.to_string()),
                None => projects.push((repo, vec![number.to_string()])),
            }
        }
    }
    for names in branches.chunks(BATCH / 2) {
        let filter = format!("sourceBranches:[{}]", quoted(names));
        for change in select(&client, &client.repo.path, &filter)? {
            for (want, found) in wants.iter().zip(&mut answers.changes) {
                if *want == Want::Branch(change.branch.clone()) {
                    found.push(change.clone());
                }
            }
        }
    }
    for (path, numbers) in projects {
        for numbers in numbers.chunks(BATCH) {
            let numbers: Vec<_> = numbers.iter().map(String::as_str).collect();
            // A linked project may be out of reach. The others still count.
            let selected = select(&client, path, &format!("iids:[{}]", quoted(&numbers)));
            let changes = match selected {
                Err(Problem::NoAccess { .. }) => continue,
                other => other?,
            };
            for change in changes {
                for (want, found) in wants.iter().zip(&mut answers.changes) {
                    let this = matches!(want, Want::Number { repo, number }
                        if repo == path && *number == change.number);
                    if this {
                        found.push(change.clone());
                    }
                }
            }
        }
    }
    Ok(answers)
}

fn read_issue(value: &Value) -> Option<Issue> {
    let labels = list(value, "/labels").iter();
    let body = value.get("description").and_then(Value::as_str);
    Some(Issue {
        number: value.get("iid")?.as_u64()?,
        title: string(value, "/title"),
        url: text::address(&string(value, "/web_url")),
        open: value.get("state").and_then(Value::as_str) == Some("opened"),
        author: string(value, "/author/username"),
        labels: labels.map(|l| string(l, "")).collect(),
        assignees: list(value, "/assignees")
            .iter()
            .map(|a| string(a, "/username"))
            .collect(),
        updated: time(value, "/updated_at").unwrap_or(0),
        body: text::block(body.unwrap_or("")),
        comments: vec![],
        more_comments: false,
    })
}

pub fn issues(client: &Client, query: &Query) -> Result<Vec<Issue>, Problem> {
    let mut place = format!(
        "/issues?order_by=updated_at&per_page={}",
        query.limit.min(100)
    );
    match query.which {
        Which::Open => place += "&state=opened",
        Which::Closed => place += "&state=closed",
        Which::All => {}
    }
    if query.mine {
        place += "&scope=assigned_to_me";
    } else if let Some(name) = &query.assignee {
        place += &format!("&assignee_username={}", encode(name));
    }
    if let Some(name) = &query.author {
        place += &format!("&author_username={}", encode(name));
    }
    if !query.labels.is_empty() {
        place += &format!("&labels={}", encode(&query.labels.join(",")));
    }
    if !query.words.is_empty() {
        place += &format!("&search={}", encode(&query.words));
    }
    let answer = rest(client, &place)?;
    let rows = answer.as_array().map_or(&[][..], Vec::as_slice);
    let issues = rows.iter().filter_map(read_issue);
    Ok(issues
        .map(|issue| Issue {
            body: String::new(),
            ..issue
        })
        .collect())
}

pub fn issue(client: &Client, number: u64) -> Result<Issue, Problem> {
    const PAGE: usize = 100;
    let mut issue = read_issue(&rest(client, &format!("/issues/{number}"))?)
        .ok_or_else(|| Problem::Other("glab printed no issue".into()))?;
    let place = format!(
        "/issues/{number}/notes?sort=desc&order_by=created_at&per_page={PAGE}\
         &activity_filter=only_comments"
    );
    let notes = rest(client, &place)?;
    let notes = notes.as_array().map_or(&[][..], Vec::as_slice);
    issue.more_comments = notes.len() == PAGE;
    // An older server ignores the filter.
    let written = notes
        .iter()
        .rev()
        .filter(|n| n.get("system").and_then(Value::as_bool) != Some(true));
    issue.comments = written
        .map(|note| Comment {
            author: string(note, "/author/username"),
            body: text::block(note.get("body").and_then(Value::as_str).unwrap_or("")),
            created: time(note, "/created_at").unwrap_or(0),
            url: format!("{}#note_{}", issue.url, count(note, "/id")),
        })
        .collect();
    Ok(issue)
}

pub fn item(client: &Client, reference: &Reference) -> Result<Item, Problem> {
    let (path, number, merge) = match reference {
        Reference::Number(n) => (client.repo.path.clone(), *n, false),
        Reference::Pull(n) => (client.repo.path.clone(), *n, true),
        Reference::Address(link) => match (&link.repo, link.number) {
            (Some(repo), Some(n)) => (repo.path.clone(), n, link.what == What::Pull),
            _ => return Err(Problem::NotFound(link.label())),
        },
    };
    let client = client.at(&path);
    if !merge {
        let issue = rest(&client, &format!("/issues/{number}"))?;
        let issue =
            read_issue(&issue).ok_or_else(|| Problem::NotFound(format!("{path}#{number}")))?;
        return Ok(Item::Issue(Box::new(issue)));
    }
    let found = select(&client, &path, &format!("iids:[\"{number}\"]"))?;
    let change = found.into_iter().next();
    let change = change.ok_or_else(|| Problem::NotFound(format!("{path}!{number}")))?;
    Ok(Item::Pull(Box::new(change)))
}

const PAGES: usize = 20;

pub fn conversation(client: &Client, number: u64, since: u64) -> Result<Snapshot, Problem> {
    let mut posts = vec![];
    let mut before = String::new();
    let mut change = None;
    let mut viewer = String::new();
    let mut more = true;
    for page in 0..PAGES {
        let first = page == 0;
        let query = format!(
            "query{{currentUser{{username}} project(fullPath:{}){{mergeRequest(iid:\"{number}\")\
             {{{} notes(filter:ONLY_COMMENTS,last:100{before}){{\
             pageInfo{{hasPreviousPage startCursor}} nodes{{id body url createdAt system \
             author{{username}} position{{newPath oldPath newLine oldLine}}}}}}}}}}}} {}",
            quote(&client.repo.path),
            if first { "...P" } else { "" },
            if first { PULL } else { "" }
        );
        let answer = client.graphql(query)?;
        if answer.pointer("/data/project").is_none_or(Value::is_null) {
            return Err(client.denied(&answer));
        }
        let missing = || Problem::NotFound(format!("{}!{number}", client.repo.path));
        let node = answer
            .pointer("/data/project/mergeRequest")
            .filter(|n| !n.is_null())
            .ok_or_else(missing)?;
        if first {
            change = Some(read_pull(node, &client.repo.host).ok_or_else(missing)?);
            viewer = string(&answer, "/data/currentUser/username");
        }
        let notes = list(node, "/notes/nodes");
        let oldest = notes.iter().filter_map(|n| time(n, "/createdAt")).min();
        for note in notes {
            if note.get("system").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let path = [
                string(note, "/position/newPath"),
                string(note, "/position/oldPath"),
            ];
            let line = ["/position/newLine", "/position/oldLine"].map(|p| count(note, p));
            let author = string(note, "/author/username");
            posts.push(Post {
                id: string(note, "/id"),
                own: !viewer.is_empty() && author == viewer,
                author,
                body: text::block(note.get("body").and_then(Value::as_str).unwrap_or("")),
                url: text::address(&string(note, "/url")),
                at: time(note, "/createdAt").unwrap_or(0),
                path: path.into_iter().find(|p| !p.is_empty()),
                line: line.into_iter().find(|n| *n > 0),
                verdict: None,
            });
        }
        let cursor = string(node, "/notes/pageInfo/startCursor");
        let previous = node.pointer("/notes/pageInfo/hasPreviousPage");
        more = previous.and_then(Value::as_bool) == Some(true)
            && !cursor.is_empty()
            && oldest.is_none_or(|t| t >= since);
        if !more {
            break;
        }
        before = format!(",before:{}", quote(&cursor));
    }
    posts.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    posts.dedup_by(|a, b| a.id == b.id);
    Ok(Snapshot {
        change: change.expect("read on the first page"),
        posts,
        incomplete: more,
    })
}
