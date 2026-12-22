//! GitHub through `gh`.
pub mod pull;
pub mod write;

use crate::{
    Answers, Client, Item, Kind, Problem, Reference, Want,
    change::{Change, Check, Checks, Outcome, Review, State},
    clock,
    issue::{Comment, Issue, Query, Which},
    link::What,
    problem::Broken,
    run, text,
    watch::{Post, Snapshot},
};
use serde_json::Value;
use std::collections::HashMap;

/// A string literal of the query language, which escapes like JSON.
pub fn quote(text: &str) -> String {
    Value::from(text).to_string()
}

pub fn string(value: &Value, path: &str) -> String {
    text::line(value.pointer(path).and_then(Value::as_str).unwrap_or(""))
}

pub fn time(value: &Value, path: &str) -> Option<u64> {
    clock::parse(value.pointer(path)?.as_str()?)
}

pub fn count(value: &Value, path: &str) -> u64 {
    value.pointer(path).and_then(Value::as_u64).unwrap_or(0)
}

pub fn list<'a>(value: &'a Value, path: &str) -> &'a [Value] {
    let found = value.pointer(path).and_then(Value::as_array);
    found.map_or(&[], Vec::as_slice)
}

impl Client {
    /// The output of one request. `partial` also accepts what a program
    /// printed before it failed, for answers that hold data beside errors.
    pub(crate) fn ask(&self, args: &[String], partial: bool) -> Result<Value, Problem> {
        let kind = self.repo.kind;
        let output = run::run(&mut self.command(args), run::REQUEST)
            .map_err(|e| Problem::of_run(e, &self.repo))?;
        let parsed = serde_json::from_slice::<Value>(&output.stdout);
        if output.success || partial {
            match parsed {
                Ok(value) => {
                    let has_data = value.pointer("/data").is_some_and(|data| match data {
                        Value::Object(map) => map.values().any(|v| !v.is_null()),
                        _ => false,
                    });
                    if output.success && value.get("errors").is_none() || partial && has_data {
                        return Ok(value);
                    }
                }
                Err(e) if output.success => {
                    return Err(Problem::Other(format!(
                        "{} printed something unexpected: {e}",
                        kind.tool()
                    )));
                }
                Err(_) => {}
            }
        }
        let variable = self.programs.token_variable(kind, &self.repo.host);
        Err(Problem::of_output(&output, &self.repo, variable))
    }

    /// The output of a request whose answer is not JSON.
    pub(crate) fn raw(
        &self,
        args: &[String],
        limits: run::Limits,
        end: bool,
    ) -> Result<run::Output, Problem> {
        let shape = run::Shape {
            end,
            ..Default::default()
        };
        let output = run::run_with(&mut self.command(args), limits, shape)
            .map_err(|e| Problem::of_run(e, &self.repo))?;
        if output.success {
            return Ok(output);
        }
        let variable = self
            .programs
            .token_variable(self.repo.kind, &self.repo.host);
        Err(Problem::of_output(&output, &self.repo, variable))
    }

    fn command(&self, args: &[String]) -> std::process::Command {
        let mut command = self.programs.command(self.repo.kind);
        command.args(args);
        if self.repo.kind == Kind::GitLab {
            command.env("GITLAB_HOST", &self.repo.host);
        }
        command
    }

    /// Send a change once. The body goes through stdin, since a long comment
    /// does not fit into an argument.
    pub(crate) fn change(
        &self,
        method: &str,
        place: &str,
        body: Option<&Value>,
    ) -> Result<Value, Broken> {
        let mut args = self.api(place);
        args.extend(["--method".into(), method.into()]);
        let body = body.map(Value::to_string);
        if body.is_some() {
            let kind = "Content-Type: application/json";
            args.extend(["--header".into(), kind.into(), "--input".into(), "-".into()]);
        }
        let shape = run::Shape {
            input: body.as_deref().map(str::as_bytes),
            ..Default::default()
        };
        let output = match run::run_with(&mut self.command(&args), run::REQUEST, shape) {
            Ok(output) => output,
            Err(failure @ (run::Failure::Missing | run::Failure::Other(_))) => {
                return Err(Broken::Refused(Problem::of_run(failure, &self.repo)));
            }
            Err(failure) => return Err(Broken::Lost(Problem::of_run(failure, &self.repo))),
        };
        let answer = serde_json::from_slice::<Value>(&output.stdout);
        // GraphQL reports a refusal inside a successful answer.
        let refused = answer.as_ref().is_ok_and(|a| a.get("errors").is_some());
        if output.success && !refused {
            // A service may have nothing to say, as after a job was started.
            return Ok(answer.unwrap_or_default());
        }
        let variable = self
            .programs
            .token_variable(self.repo.kind, &self.repo.host);
        Err(Problem::of_change(&output, &self.repo, variable))
    }

    pub(crate) fn graphql(&self, query: String) -> Result<Value, Problem> {
        let mut args = self.api("graphql");
        args.extend(["-f".into(), format!("query={query}")]);
        self.ask(&args, true)
    }

    /// The arguments for `place` on the host. glab refuses a host with a port
    /// here and takes it only from the variable that `ask` sets.
    pub(crate) fn api(&self, place: &str) -> Vec<String> {
        let mut args = vec!["api".to_owned()];
        if self.repo.kind == Kind::GitHub || !self.repo.host.contains(':') {
            args.extend(["--hostname".into(), self.repo.host.clone()]);
        }
        args.push(place.to_owned());
        args
    }

    /// `owner:"o",name:"r"` for a path.
    fn owner_and_name(path: &str) -> String {
        let (owner, name) = path.split_once('/').unwrap_or((path, ""));
        format!("owner:{},name:{}", quote(owner), quote(name))
    }

    /// Why an answer has no repository. The reason is in its errors.
    pub(crate) fn denied(&self, answer: &Value) -> Problem {
        let messages: Vec<_> = list(answer, "/errors")
            .iter()
            .map(|e| string(e, "/message"))
            .collect();
        if messages.is_empty() {
            return Problem::NoAccess {
                repo: self.repo.clone(),
                account: None,
                other: None,
            };
        }
        let output = run::Output {
            success: false,
            code: None,
            stdout: vec![],
            stderr: messages.join("\n"),
            cut: false,
        };
        Problem::of_output(&output, &self.repo, None)
    }

    fn repository(&self) -> String {
        format!("repository({})", Self::owner_and_name(&self.repo.path))
    }
}

pub fn parent(client: &Client) -> Result<Option<String>, Problem> {
    let query = format!(
        "query{{{}{{nameWithOwner parent{{nameWithOwner}}}}}}",
        client.repository()
    );
    let answer = client.graphql(query)?;
    // Without a parent the name can still differ from the remote's, because
    // the service keeps answering to the name before a change.
    let names = ["/parent", ""].map(|p| format!("/data/repository{p}/nameWithOwner"));
    let mut names = names.iter().map(|p| string(&answer, p));
    Ok(names.find(|n| !n.is_empty()))
}

/// The fields of a pull request. The rollup lists every attempt of a check,
/// so the workflow and event are needed to tell which are the same check.
pub const PULL: &str = "fragment P on PullRequest{number title url state isDraft \
author{login} headRefName headRefOid baseRefName mergeable reviewDecision updatedAt \
maintainerCanModify isCrossRepository headRepository{nameWithOwner} baseRepository{nameWithOwner} \
reviewThreads(first:100){nodes{isResolved}} \
statusCheckRollup{state contexts(first:100){totalCount nodes{__typename \
...on CheckRun{databaseId name status conclusion detailsUrl startedAt completedAt \
checkSuite{workflowRun{event workflow{name}}}} \
...on StatusContext{context state targetUrl createdAt}}}}}";

fn outcome(node: &Value) -> Outcome {
    let word = |path| node.pointer(path).and_then(Value::as_str).unwrap_or("");
    let state = match word("/__typename") {
        "CheckRun" if word("/status") != "COMPLETED" => return Outcome::Pending,
        "CheckRun" => word("/conclusion"),
        _ => word("/state"),
    };
    match state {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => Outcome::Passed,
        "PENDING" | "EXPECTED" | "STALE" | "" => Outcome::Pending,
        _ => Outcome::Failed,
    }
}

/// The last attempt of each check.
fn newest(nodes: &[Value]) -> Vec<&Value> {
    let mut newest: Vec<(String, u64, &Value)> = vec![];
    for node in nodes {
        let run = node.pointer("/__typename").and_then(Value::as_str) == Some("CheckRun");
        let (key, started) = if run {
            let workflow = string(node, "/checkSuite/workflowRun/workflow/name");
            let event = string(node, "/checkSuite/workflowRun/event");
            let key = format!("{workflow}\n{event}\n{}", string(node, "/name"));
            // A run that has not started is newer than any that has.
            (key, time(node, "/startedAt").unwrap_or(u64::MAX))
        } else {
            let created = time(node, "/createdAt").unwrap_or(0);
            (string(node, "/context"), created)
        };
        match newest.iter_mut().find(|(k, ..)| *k == key) {
            Some(entry) if entry.1 <= started => *entry = (key, started, node),
            Some(_) => {}
            None => newest.push((key, started, node)),
        }
    }
    newest.into_iter().map(|(_, _, node)| node).collect()
}

/// The name of a check with its workflow in front.
fn check_name(node: &Value) -> String {
    let workflow = string(node, "/checkSuite/workflowRun/workflow/name");
    let name = string(node, "/name");
    if node.get("name").is_none() {
        string(node, "/context")
    } else if workflow.is_empty() {
        name
    } else {
        format!("{workflow} / {name}")
    }
}

/// What tells one attempt of a check from the next.
fn check_id(node: &Value) -> String {
    if node.get("name").is_some() {
        return count(node, "/databaseId").to_string();
    }
    let context = string(node, "/context");
    format!("{context} {}", string(node, "/createdAt"))
}

fn checks(pull: &Value) -> Checks {
    let nodes = list(pull, "/statusCheckRollup/contexts/nodes");
    let newest = newest(nodes);
    let mut checks = Checks {
        total: newest.len() as u32,
        ..Checks::default()
    };
    for node in newest {
        let run = node.get("name").is_some();
        let ended = time(node, if run { "/completedAt" } else { "/createdAt" });
        match outcome(node) {
            Outcome::Pending => {
                checks.pending += 1;
                continue;
            }
            Outcome::Passed => {}
            Outcome::Failed => {
                let place = if run { "/detailsUrl" } else { "/targetUrl" };
                checks.failing.push(Check {
                    id: check_id(node),
                    name: check_name(node),
                    url: text::address(&string(node, place)),
                });
            }
        }
        checks.ended = checks.ended.max(ended);
    }
    checks.outcome = if !checks.failing.is_empty() {
        Some(Outcome::Failed)
    } else if checks.pending > 0 {
        Some(Outcome::Pending)
    } else {
        (checks.total > 0).then_some(Outcome::Passed)
    };
    // Beyond the first hundred only the service's own verdict is known.
    let all = count(pull, "/statusCheckRollup/contexts/totalCount") as u32;
    if all as usize > nodes.len() {
        checks.total = all;
        checks.outcome = Some(match string(pull, "/statusCheckRollup/state").as_str() {
            "SUCCESS" => Outcome::Passed,
            "FAILURE" | "ERROR" => Outcome::Failed,
            _ => Outcome::Pending,
        });
        if checks.outcome == Some(Outcome::Pending) {
            checks.pending = checks.pending.max(1);
        }
    }
    checks
}

fn read_pull(value: &Value) -> Option<Change> {
    let number = value.get("number")?.as_u64()?;
    let draft = value.get("isDraft").and_then(Value::as_bool) == Some(true);
    let state = match value.get("state")?.as_str()? {
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ if draft => State::Draft,
        _ => State::Open,
    };
    let source = string(value, "/headRepository/nameWithOwner");
    let cross = value.get("isCrossRepository").and_then(Value::as_bool) == Some(true);
    let threads = list(value, "/reviewThreads/nodes").iter();
    Some(Change {
        number,
        title: string(value, "/title"),
        url: text::address(&string(value, "/url")),
        repo: string(value, "/baseRepository/nameWithOwner"),
        author: string(value, "/author/login"),
        state,
        branch: string(value, "/headRefName"),
        source: Some(source).filter(|s| !s.is_empty()),
        base: string(value, "/baseRefName"),
        head: string(value, "/headRefOid"),
        checks: checks(value),
        review: match value.get("reviewDecision").and_then(Value::as_str) {
            Some("APPROVED") => Review::Approved,
            Some("CHANGES_REQUESTED") => Review::ChangesRequested,
            Some("REVIEW_REQUIRED") => Review::Required,
            _ => Review::None,
        },
        unresolved: threads
            .filter(|t| t.get("isResolved").and_then(Value::as_bool) == Some(false))
            .count() as u32,
        conflict: match value.get("mergeable").and_then(Value::as_str) {
            Some("CONFLICTING") => Some(true),
            Some("MERGEABLE") => Some(false),
            _ => None,
        },
        editable: !cross || value.get("maintainerCanModify").and_then(Value::as_bool) == Some(true),
        updated: time(value, "/updatedAt").unwrap_or(0),
    })
}

/// Branches in one request. More would take the service too long to answer.
const BATCH: usize = 40;

pub fn changes(client: &Client, wants: &[Want]) -> Result<Answers, Problem> {
    let mut answers = Answers::default();
    for wants in wants.chunks(BATCH) {
        let mut branches = String::new();
        let mut numbers = String::new();
        for (i, want) in wants.iter().enumerate() {
            match want {
                Want::Branch(name) => {
                    branches += &format!(
                        " w{i}:pullRequests(headRefName:{},first:4,\
                         orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...P}}}}",
                        quote(name)
                    );
                }
                Want::Number { repo, number } => {
                    numbers += &format!(
                        " w{i}:repository({}){{n:issueOrPullRequest(number:{number}){{...P}}}}",
                        Client::owner_and_name(repo)
                    );
                }
            }
        }
        let mut query = "query{rateLimit{remaining resetAt}".to_owned();
        if !branches.is_empty() {
            // A fork's own pull requests are in its parent.
            query += &format!(
                " repository({}){{nameWithOwner{branches} parent{{{branches}}}}}",
                Client::owner_and_name(&client.repo.path)
            );
        }
        query += &format!("{numbers}}} {PULL}");
        let answer = client.graphql(query)?;
        let data = answer.get("data").cloned().unwrap_or_default();
        // Without the repository nothing is known about its branches.
        if !branches.is_empty() && data.get("repository").is_none_or(Value::is_null) {
            return Err(client.denied(&answer));
        }
        let name = string(&data, "/repository/nameWithOwner");
        answers.name = Some(name).filter(|n| !n.is_empty()).or(answers.name);
        for (i, want) in wants.iter().enumerate() {
            let mut found = vec![];
            if let Want::Number { .. } = want {
                found.extend(data.pointer(&format!("/w{i}/n")).and_then(read_pull));
            } else {
                for place in ["", "/parent"] {
                    let path = format!("/repository{place}/w{i}/nodes");
                    found.extend(list(&data, &path).iter().filter_map(read_pull));
                }
                found.sort_by_key(|c| std::cmp::Reverse(c.updated));
            }
            answers.changes.push(found);
        }
        answers.remaining = data.pointer("/rateLimit/remaining").and_then(|n| {
            let reset = time(&data, "/rateLimit/resetAt")?;
            Some((n.as_u64()?, reset))
        });
    }
    Ok(answers)
}

const ISSUE: &str = "number,title,url,state,author,labels,assignees,updatedAt";

fn names(value: &Value, path: &str, name: &str) -> Vec<String> {
    list(value, path).iter().map(|v| string(v, name)).collect()
}

fn read_issue(value: &Value) -> Option<Issue> {
    let body = value.get("body").and_then(Value::as_str).unwrap_or("");
    let comments = list(value, "/comments").iter().map(|c| Comment {
        author: string(c, "/author/login"),
        body: text::block(c.get("body").and_then(Value::as_str).unwrap_or("")),
        created: time(c, "/createdAt").unwrap_or(0),
        url: text::address(&string(c, "/url")),
    });
    Some(Issue {
        number: value.get("number")?.as_u64()?,
        title: string(value, "/title"),
        url: text::address(&string(value, "/url")),
        open: value.get("state").and_then(Value::as_str) == Some("OPEN"),
        author: string(value, "/author/login"),
        labels: names(value, "/labels", "/name"),
        assignees: names(value, "/assignees", "/login"),
        updated: time(value, "/updatedAt").unwrap_or(0),
        body: text::block(body),
        comments: comments.collect(),
        more_comments: false,
    })
}

pub fn issues(client: &Client, query: &Query) -> Result<Vec<Issue>, Problem> {
    let mut args = vec![
        "issue".to_owned(),
        "list".into(),
        format!("--repo={}", client.repo),
        format!("--json={ISSUE}"),
        format!("--limit={}", query.limit),
        format!(
            "--state={}",
            match query.which {
                Which::Open => "open",
                Which::Closed => "closed",
                Which::All => "all",
            }
        ),
    ];
    let assignee = if query.mine {
        Some("@me")
    } else {
        query.assignee.as_deref()
    };
    args.extend(assignee.map(|a| format!("--assignee={a}")));
    args.extend(query.author.iter().map(|a| format!("--author={a}")));
    args.extend(query.labels.iter().map(|l| {
        // The option splits at commas and reads quotes like a CSV file.
        format!("--label=\"{}\"", l.replace('"', "\"\""))
    }));
    if !query.words.is_empty() {
        args.push(format!("--search={}", query.words));
    }
    let answer = client.ask(&args, false)?;
    let rows = answer.as_array().map_or(&[][..], Vec::as_slice);
    Ok(rows.iter().filter_map(read_issue).collect())
}

pub fn issue(client: &Client, number: u64) -> Result<Issue, Problem> {
    let args = [
        "issue".to_owned(),
        "view".into(),
        number.to_string(),
        format!("--repo={}", client.repo),
        format!("--json={ISSUE},body,comments"),
    ];
    let answer = client.ask(&args, false)?;
    read_issue(&answer).ok_or_else(|| Problem::Other("gh printed no issue".into()))
}

pub fn item(client: &Client, reference: &Reference) -> Result<Item, Problem> {
    let (path, number) = match reference {
        Reference::Number(n) | Reference::Pull(n) => (client.repo.path.clone(), *n),
        Reference::Address(link) => match (&link.repo, link.number) {
            (Some(repo), Some(n)) => (repo.path.clone(), n),
            _ => return Err(Problem::NotFound(link.label())),
        },
    };
    let client = client.at(&path);
    let query = format!(
        "query{{{}{{n:issueOrPullRequest(number:{number}){{__typename ...P \
         ...on Issue{{number title url state updatedAt author{{login}}}}}}}}}} {PULL}",
        client.repository()
    );
    let answer = client.graphql(query)?;
    let missing = || Problem::NotFound(format!("{path}#{number}"));
    if answer
        .pointer("/data/repository")
        .is_none_or(Value::is_null)
    {
        return Err(client.denied(&answer));
    }
    let node = answer.pointer("/data/repository/n").ok_or_else(missing)?;
    if node.get("__typename").and_then(Value::as_str) == Some("PullRequest") {
        let change = read_pull(node).ok_or_else(missing)?;
        return Ok(Item::Pull(Box::new(change)));
    }
    let wants_pull = matches!(reference, Reference::Pull(_))
        || matches!(reference, Reference::Address(link) if link.what == What::Pull);
    if wants_pull {
        return Err(missing());
    }
    let issue = read_issue(node).ok_or_else(missing)?;
    Ok(Item::Issue(Box::new(issue)))
}

/// Pages of comments to read back. Each holds up to a hundred.
const PAGES: usize = 20;

pub fn conversation(client: &Client, number: u64, since: u64) -> Result<Snapshot, Problem> {
    let mut posts: HashMap<String, Post> = HashMap::new();
    let mut before = [String::new(), String::new()];
    let mut open = [true, true];
    let mut change = None;
    let mut viewer = String::new();
    for page in 0..PAGES {
        let mut parts = String::new();
        if open[0] {
            parts += &format!(
                " comments(last:100{}){{pageInfo{{hasPreviousPage startCursor}} \
                 nodes{{id url body createdAt author{{login}}}}}}",
                before[0]
            );
        }
        if open[1] {
            // A comment on a line appears when its review is submitted, which
            // can be long after it was written.
            parts += &format!(
                " reviews(last:50{}){{pageInfo{{hasPreviousPage startCursor}} \
                 nodes{{id url body state submittedAt author{{login}} \
                 comments(first:100){{totalCount nodes{{id url body path line originalLine}}}}}}}}",
                before[1]
            );
        }
        let fields = if page == 0 { "...P" } else { "" };
        let query = format!(
            "query{{viewer{{login}} {}{{pullRequest(number:{number}){{{fields}{parts}}}}}}} {}",
            client.repository(),
            if page == 0 { PULL } else { "" }
        );
        let answer = client.graphql(query)?;
        let missing = || Problem::NotFound(format!("{}#{number}", client.repo.path));
        if answer
            .pointer("/data/repository")
            .is_none_or(Value::is_null)
        {
            return Err(client.denied(&answer));
        }
        let node = answer
            .pointer("/data/repository/pullRequest")
            .filter(|n| !n.is_null())
            .ok_or_else(missing)?;
        if page == 0 {
            change = Some(read_pull(node).ok_or_else(missing)?);
            viewer = string(&answer, "/data/viewer/login");
        }
        for (i, (place, at)) in [("comments", "/createdAt"), ("reviews", "/submittedAt")]
            .into_iter()
            .enumerate()
        {
            if !open[i] {
                continue;
            }
            let nodes = list(node, &format!("/{place}/nodes"));
            let oldest = nodes.iter().filter_map(|n| time(n, at)).min();
            for value in nodes {
                for post in posts_of(value, at) {
                    posts.insert(post.id.clone(), post);
                }
            }
            let cursor = string(node, &format!("/{place}/pageInfo/startCursor"));
            let more = node.pointer(&format!("/{place}/pageInfo/hasPreviousPage"));
            open[i] = more.and_then(Value::as_bool) == Some(true)
                && !cursor.is_empty()
                && oldest.is_none_or(|t| t >= since);
            before[i] = format!(",before:{}", quote(&cursor));
        }
        if !open[0] && !open[1] {
            break;
        }
    }
    let mut posts: Vec<_> = posts.into_values().collect();
    for post in &mut posts {
        post.own = !viewer.is_empty() && post.author == viewer;
    }
    posts.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    Ok(Snapshot {
        change: change.expect("read on the first page"),
        posts,
        incomplete: open[0] || open[1],
    })
}

/// A comment, or a review with the comments on lines that came with it.
fn posts_of(value: &Value, at: &str) -> Vec<Post> {
    // A review that is not submitted yet is only visible to its author.
    let Some(at) = time(value, at) else {
        return vec![];
    };
    let body = |v: &Value| text::block(v.get("body").and_then(Value::as_str).unwrap_or(""));
    let author = string(value, "/author/login");
    let lines = list(value, "/comments/nodes");
    let verdict = match value.get("state").and_then(Value::as_str) {
        Some("APPROVED") => Some(Review::Approved),
        Some("CHANGES_REQUESTED") => Some(Review::ChangesRequested),
        _ => None,
    };
    let mut posts = vec![];
    let mut own = Post {
        id: string(value, "/id"),
        author: author.clone(),
        body: body(value),
        url: text::address(&string(value, "/url")),
        at,
        verdict,
        ..Post::default()
    };
    let hidden = count(value, "/comments/totalCount").saturating_sub(lines.len() as u64);
    if hidden > 0 {
        own.body += &format!("\n({hidden} more comments in this review)");
    }
    if verdict.is_some() || !own.body.is_empty() || value.get("state").is_none() {
        posts.push(own);
    }
    posts.extend(lines.iter().map(|line| {
        let number = line.get("line").and_then(Value::as_u64);
        Post {
            id: string(line, "/id"),
            author: author.clone(),
            body: body(line),
            url: text::address(&string(line, "/url")),
            at,
            path: Some(string(line, "/path")).filter(|p| !p.is_empty()),
            line: number.or_else(|| line.get("originalLine").and_then(Value::as_u64)),
            ..Post::default()
        }
    }));
    posts
}
