//! Changes to a pull request on GitHub. Each is one request.
use crate::{
    Client, Subject,
    act::{Act, Order},
    problem::Broken,
    pull::Method,
};
use serde_json::{Value, json};

fn mutate(client: &Client, name: &str, kind: &str, input: Value) -> Result<Value, Broken> {
    let query =
        format!("mutation($input:{kind}Input!){{{name}(input:$input){{clientMutationId}}}}");
    let body = json!({"query": query, "variables": {"input": input}});
    client.change("POST", "graphql", Some(&body))
}

fn order(subject: &Subject, order: &Order) -> Value {
    json!({
        "pullRequestId": subject.node,
        "expectedHeadOid": order.head,
        "mergeMethod": match order.method {
            Method::Merge => "MERGE",
            Method::Squash => "SQUASH",
            Method::Rebase => "REBASE",
        },
    })
}

pub fn send(client: &Client, subject: &Subject, act: &Act) -> Result<Option<u64>, Broken> {
    let node = &subject.node;
    let pull = json!({"pullRequestId": node});
    let run = |repo: &str, place: String| {
        client.change("POST", &format!("repos/{repo}/actions/{place}"), None)
    };
    match act {
        Act::Create(draft) => {
            let owner = draft.source.split('/').next().unwrap_or_default();
            let mut body = json!({
                "title": draft.title,
                "body": draft.body,
                "base": draft.base,
                "head": format!("{owner}:{}", draft.branch),
                "draft": draft.draft,
            });
            if !draft.source.eq_ignore_ascii_case(&client.repo.path) {
                // Two forks of one owner have the same `head`.
                body["head_repo"] = draft.source.split('/').nth(1).into();
            }
            let place = format!("repos/{}/pulls", client.repo.path);
            let answer = client.change("POST", &place, Some(&body))?;
            return Ok(answer.get("number").and_then(Value::as_u64));
        }
        Act::Comment { body } => mutate(
            client,
            "addComment",
            "AddComment",
            json!({"subjectId": node, "body": body}),
        ),
        Act::Reply { thread, body } => mutate(
            client,
            "addPullRequestReviewThreadReply",
            "AddPullRequestReviewThreadReply",
            json!({"pullRequestReviewThreadId": thread, "body": body}),
        ),
        Act::Resolve { thread, resolved } => {
            let (name, kind) = if *resolved {
                ("resolveReviewThread", "ResolveReviewThread")
            } else {
                ("unresolveReviewThread", "UnresolveReviewThread")
            };
            mutate(client, name, kind, json!({"threadId": thread}))
        }
        Act::Rerun { repo, job } => run(repo, format!("jobs/{job}/rerun")),
        Act::RerunFailed { repo, run: id } => run(repo, format!("runs/{id}/rerun-failed-jobs")),
        Act::Ready => mutate(
            client,
            "markPullRequestReadyForReview",
            "MarkPullRequestReadyForReview",
            pull,
        ),
        Act::Close => mutate(client, "closePullRequest", "ClosePullRequest", pull),
        Act::Reopen => mutate(client, "reopenPullRequest", "ReopenPullRequest", pull),
        Act::Merge(o) if o.queue => mutate(
            client,
            "enqueuePullRequest",
            "EnqueuePullRequest",
            json!({"pullRequestId": node, "expectedHeadOid": o.head}),
        ),
        Act::Merge(o) => mutate(
            client,
            "mergePullRequest",
            "MergePullRequest",
            order(subject, o),
        ),
        Act::Auto(o) => mutate(
            client,
            "enablePullRequestAutoMerge",
            "EnablePullRequestAutoMerge",
            order(subject, o),
        ),
        Act::CancelAuto { queue: true } => mutate(
            client,
            "dequeuePullRequest",
            "DequeuePullRequest",
            json!({"id": node}),
        ),
        Act::CancelAuto { .. } => mutate(
            client,
            "disablePullRequestAutoMerge",
            "DisablePullRequestAutoMerge",
            pull,
        ),
    }
    .map(|_| None)
}
