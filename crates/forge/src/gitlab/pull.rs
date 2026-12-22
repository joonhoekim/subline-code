//! One merge request with its jobs, threads and what a merge needs, and
//! lists of them.
use super::{PULL, encode, outcome, quote, read_pull, rest, select};
use crate::{
    Client, Problem,
    change::{Change, Outcome, Query, Review, Role, State},
    github::{count, list as nodes, string, time},
    issue::Which,
    pull::{Fate, Gate, Handle, Job, Merge, Method, Pull, Remark, Rights, Thread},
    run, text,
};
use serde_json::Value;

/// Pages of discussions to read, a hundred each.
const PAGES: usize = 5;
const PAGE: usize = 100;

fn yes(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool) == Some(true)
}

pub fn read(client: &Client, number: u64) -> Result<Pull, Problem> {
    let query = format!(
        "query{{currentUser{{username}} project(fullPath:{}){{mergeRequest(iid:\"{number}\")\
         {{...P userPermissions{{canMerge createNote updateMergeRequest}} \
         diffStatsSummary{{additions deletions fileCount}} \
         headPipeline{{id jobs(first:100){{count nodes{{id name status webPath allowFailure \
         startedAt finishedAt retried}}}}}}}}}}}} {PULL}",
        quote(&client.repo.path)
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
    let change = read_pull(node, &client.repo.host).ok_or_else(missing)?;
    let project = rest(client, "")?;
    let request = rest(client, &format!("/merge_requests/{number}"))?;
    let (mut threads, mut remarks, mut more) = (vec![], vec![], false);
    let head = string(&request, "/sha");
    for page in 1..=PAGES {
        let place = format!("/merge_requests/{number}/discussions?per_page={PAGE}&page={page}");
        let found = rest(client, &place)?;
        let found = found.as_array().map_or(&[][..], Vec::as_slice);
        for discussion in found {
            read_discussion(discussion, &head, &change.url, &mut threads, &mut remarks);
        }
        more = found.len() == PAGE;
        if !more {
            break;
        }
    }
    if threads
        .iter()
        .any(|(t, _): &(Thread, _)| t.path.is_some() && !t.outdated)
    {
        // The threads come without their code. It is worth no failure.
        let patch = diff(client, number).unwrap_or_default();
        let patch = String::from_utf8_lossy(&patch);
        for (thread, place) in &mut threads {
            if !thread.outdated {
                thread.code = code(&patch, place);
            }
        }
    }
    let open = change.state.is_open();
    let update = yes(node, "/userPermissions/updateMergeRequest");
    let jobs = nodes(node, "/headPipeline/jobs/nodes");
    let all = count(node, "/headPipeline/jobs/count");
    let may = yes(node, "/userPermissions/canMerge");
    Ok(Pull {
        viewer: string(&answer, "/data/currentUser/username"),
        node: String::new(),
        body: text::block(
            request
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        added: node
            .pointer("/diffStatsSummary/additions")
            .and_then(Value::as_u64),
        removed: node
            .pointer("/diffStatsSummary/deletions")
            .and_then(Value::as_u64),
        files: node
            .pointer("/diffStatsSummary/fileCount")
            .and_then(Value::as_u64),
        more_jobs: all.saturating_sub(jobs.len() as u64),
        jobs: jobs
            .iter()
            .filter(|j| !yes(j, "/retried"))
            .map(|j| job(client, j, count_id(&string(node, "/headPipeline/id"))))
            .collect(),
        more_threads: more,
        more_remarks: more,
        threads: threads.into_iter().map(|(t, _)| t).collect(),
        remarks,
        merge: merge(&project, &request, &change, may),
        rights: Rights {
            comment: yes(node, "/userPermissions/createNote"),
            rerun: may || update,
            ready: change.state == State::Draft && update,
            close: open && update,
            reopen: change.state == State::Closed && update,
        },
        change,
    })
}

/// The number at the end of `gid://gitlab/Ci::Build/12`.
fn count_id(gid: &str) -> Option<u64> {
    gid.rsplit('/').next()?.parse().ok()
}

fn job(client: &Client, node: &Value, run: Option<u64>) -> Job {
    let path = string(node, "/webPath");
    // A request from a fork runs its jobs there.
    let repo = path.split_once("/-/").map(|(p, _)| p.trim_matches('/'));
    let repo = repo.filter(|r| !r.is_empty()).unwrap_or(&client.repo.path);
    let id = string(node, "/id");
    let status = string(node, "/status");
    let forgiven = yes(node, "/allowFailure");
    let outcome = match outcome(&status) {
        Outcome::Failed if forgiven => Outcome::Passed,
        other => other,
    };
    let mut word = status.to_lowercase().replace('_', " ");
    if forgiven && status == "FAILED" {
        word = "failed, which is allowed".into();
    }
    Job {
        name: string(node, "/name"),
        url: if path.is_empty() {
            String::new()
        } else {
            text::address(&format!("https://{}{path}", client.repo.host))
        },
        outcome,
        word,
        required: false,
        started: time(node, "/startedAt"),
        ended: time(node, "/finishedAt"),
        steps: vec![],
        more_steps: 0,
        handle: count_id(&id).map(|job| Handle {
            repo: repo.to_owned(),
            job,
            run,
        }),
        id,
    }
}

/// Where a thread is in the diff.
#[derive(Default)]
struct Place {
    path: String,
    old: Option<u64>,
    new: Option<u64>,
}

fn read_discussion(
    value: &Value,
    head: &str,
    url: &str,
    threads: &mut Vec<(Thread, Place)>,
    remarks: &mut Vec<Remark>,
) {
    let notes: Vec<_> = nodes(value, "/notes")
        .iter()
        .filter(|n| !yes(n, "/system"))
        .collect();
    let Some(first) = notes.first() else { return };
    let said = notes.iter().map(|note| Remark {
        id: count(note, "/id").to_string(),
        author: string(note, "/author/username"),
        body: text::block(note.get("body").and_then(Value::as_str).unwrap_or("")),
        url: format!("{url}#note_{}", count(note, "/id")),
        at: time(note, "/created_at").unwrap_or(0),
        verdict: None,
    });
    if yes(value, "/individual_note") {
        remarks.extend(said);
        return;
    }
    let names = ["/position/new_path", "/position/old_path"].map(|p| string(first, p));
    let number = |path: &str| first.pointer(path).and_then(Value::as_u64);
    let place = Place {
        path: names
            .into_iter()
            .find(|n| !n.is_empty())
            .unwrap_or_default(),
        old: number("/position/old_line"),
        new: number("/position/new_line"),
    };
    let open: Vec<_> = notes.iter().filter(|n| yes(n, "/resolvable")).collect();
    let resolved = !open.is_empty() && open.iter().all(|n| yes(n, "/resolved"));
    let by = open.iter().rev();
    let by = by
        .map(|n| string(n, "/resolved_by/username"))
        .find(|n| !n.is_empty());
    threads.push((
        Thread {
            id: string(value, "/id"),
            path: Some(place.path.clone()).filter(|p| !p.is_empty()),
            line: place.new.or(place.old),
            code: vec![],
            resolved,
            resolved_by: by.filter(|_| resolved),
            outdated: !place.path.is_empty() && string(first, "/position/head_sha") != head,
            can_reply: true,
            can_resolve: !open.is_empty(),
            remarks: said.collect(),
            hidden: 0,
        },
        place,
    ));
}

/// The line of a thread in a diff with three lines above it.
fn code(patch: &str, place: &Place) -> Vec<String> {
    let mut here = false;
    let mut numbers = None;
    let mut lines: Vec<&str> = vec![];
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            (here, numbers) = (false, None);
        } else if numbers.is_none() && (line.starts_with("--- ") || line.starts_with("+++ ")) {
            // A path may start with a or b, and a removed file has no new one.
            let name = line[4..].split('\t').next().unwrap_or("");
            here |= name.get(2..) == Some(&place.path);
        } else if let Some(rest) = line.strip_prefix("@@ -").filter(|_| here) {
            let start = |text: &str| text.split([',', ' ']).next()?.parse::<u64>().ok();
            numbers = rest
                .split_once(" +")
                .and_then(|(old, new)| Some((start(old)?, start(new)?)));
            lines.clear();
        } else if let Some((old, new)) = &mut numbers {
            lines.push(line);
            let (in_old, in_new) = match line.as_bytes().first() {
                Some(b'+') => (false, true),
                Some(b'-') => (true, false),
                Some(b'\\') => (false, false),
                _ => (true, true),
            };
            let hit = match (place.new, place.old) {
                (Some(line), _) => in_new && line == *new,
                (None, Some(line)) => in_old && line == *old,
                _ => false,
            };
            if hit {
                let shown = &lines[lines.len().saturating_sub(4)..];
                return shown.iter().map(|l| text::block(l)).collect();
            }
            *old += u64::from(in_old);
            *new += u64::from(in_new);
        }
    }
    vec![]
}

/// What the state of a merge means for the user.
fn need(status: &str, base: &str) -> String {
    match status {
        "ci_must_pass" => "The pipeline to pass".into(),
        "ci_still_running" => "The pipeline to end".into(),
        "conflict" | "broken_status" => format!("Its conflicts with {base} resolved"),
        "discussions_not_resolved" => "All threads resolved".into(),
        "draft_status" => "It is a draft. Mark it as ready first".into(),
        "not_approved" => "An approval".into(),
        "need_rebase" => format!("The newest commits of {base}"),
        "requested_changes" => "Another review by the one who requested changes".into(),
        "merge_request_blocked" | "blocked_status" => "Another merge request merged first".into(),
        "external_status_checks" | "status_checks_must_pass" => {
            "The checks of another service to pass".into()
        }
        other => format!("What GitLab calls {}", other.replace('_', " ")),
    }
}

fn merge(project: &Value, request: &Value, change: &Change, may: bool) -> Merge {
    if !change.state.is_open() {
        return Merge::default();
    }
    let status = string(request, "/detailed_merge_status");
    let gate = match status.as_str() {
        "mergeable" => Gate::Open,
        "" | "checking" | "unchecked" | "preparing" | "approvals_syncing" => Gate::Unknown,
        _ => Gate::Shut,
    };
    let mut needs = vec![];
    if gate == Gate::Shut {
        needs.push(need(&status, &change.base));
        // GitLab names one reason. These can be read off.
        if status != "not_approved" && change.review == Review::Required {
            needs.push("An approval".into());
        }
    }
    let usual = match string(project, "/merge_method").as_str() {
        "ff" => Method::Rebase,
        _ => Method::Merge,
    };
    let squash = yes(request, "/squash");
    let methods = match string(project, "/squash_option").as_str() {
        _ if !may => vec![],
        "never" => vec![usual],
        "always" => vec![Method::Squash],
        _ if squash => vec![Method::Squash, usual],
        _ => vec![usual, Method::Squash],
    };
    let chosen = |path| request.pointer(path).and_then(Value::as_bool);
    let delete = chosen("/should_remove_source_branch")
        .or_else(|| chosen("/force_remove_source_branch"))
        .unwrap_or_else(|| yes(project, "/remove_source_branch_after_merge"));
    Merge {
        gate,
        needs,
        methods,
        branch: Fate::Choice(delete),
        auto: may && gate == Gate::Shut && change.checks.outcome == Some(Outcome::Pending),
        waiting: yes(request, "/merge_when_pipeline_succeeds"),
        queue: false,
        queued: false,
    }
}

pub fn list(client: &Client, repos: &[String], query: &Query) -> Result<Vec<Change>, Problem> {
    let mut filter = vec![];
    match query.which {
        Which::Open => filter.push("state:opened".to_owned()),
        Which::Closed => filter.push("state:closed".into()),
        Which::All => {}
    }
    let role = match query.role {
        Role::Any => None,
        Role::Author => Some("authorUsername"),
        Role::Reviewer => Some("reviewerUsername"),
    };
    if let Some(role) = role {
        let answer = client.graphql("query{currentUser{username}}".into())?;
        let name = string(&answer, "/data/currentUser/username");
        filter.push(format!("{role}:{}", quote(&name)));
    }
    if !query.words.is_empty() {
        filter.push(format!("search:{}", quote(&query.words)));
    }
    let mut found = vec![];
    let mut failure = None;
    for repo in repos {
        // One project out of reach does not hide the others.
        let filter = if filter.is_empty() {
            "draft:null".to_owned()
        } else {
            filter.join(",")
        };
        match select(client, repo, &filter) {
            Ok(changes) => found.extend(changes),
            Err(problem) => failure = Some(problem),
        }
    }
    match failure {
        Some(problem) if found.is_empty() => return Err(problem),
        _ => {}
    }
    found.sort_by_key(|c| std::cmp::Reverse(c.updated));
    found.truncate(query.limit as usize);
    Ok(found)
}

pub fn diff(client: &Client, number: u64) -> Result<Vec<u8>, Problem> {
    let place = format!(
        "projects/{}/merge_requests/{number}/raw_diffs",
        encode(&client.repo.path)
    );
    let output = client.raw(&client.api(&place), run::REQUEST, false)?;
    Ok(output.stdout)
}

pub fn default_branch(client: &Client) -> Result<String, Problem> {
    let name = string(&rest(client, "")?, "/default_branch");
    if name.is_empty() {
        return Err(Problem::Other("The project has no branch yet".into()));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_of_a_thread_is_found_by_the_line_of_its_side() {
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n\
            diff --git a/b/y b/b/y\n--- a/b/y\n+++ b/b/y\n@@ -10,4 +10,4 @@ fn f\n a\n b\n c\n-old\n+new\n d\n";
        let at = |path: &str, old, new| {
            let place = Place {
                path: path.into(),
                old,
                new,
            };
            code(patch, &place)
        };
        assert_eq!(at("b/y", None, Some(13)), [" b", " c", "-old", "+new"]);
        assert_eq!(at("b/y", Some(13), None), [" a", " b", " c", "-old"]);
        assert_eq!(at("x", Some(1), Some(1)), [" one"]);
        assert!(at("y", None, Some(13)).is_empty());
        assert!(at("x", None, Some(90)).is_empty());
    }
}
