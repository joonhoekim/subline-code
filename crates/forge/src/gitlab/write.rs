//! Changes to a merge request on GitLab. Each is one request.
use super::{encode, place, quote};
use crate::{
    Client, Subject,
    act::{Act, Order},
    problem::{Broken, Problem},
    pull::Method,
};
use serde_json::{Value, json};

fn order(order: &Order) -> Value {
    let mut body = json!({"sha": order.head, "squash": order.method == Method::Squash});
    if let Some(delete) = order.delete_branch {
        body["should_remove_source_branch"] = delete.into();
    }
    body
}

pub fn send(client: &Client, subject: &Subject, act: &Act) -> Result<Option<u64>, Broken> {
    let path = &client.repo.path;
    let number = subject.number;
    let request = |rest: &str| place(path, &format!("/merge_requests/{number}{rest}"));
    let thread = |id: &str, rest: &str| request(&format!("/discussions/{}{rest}", encode(id)));
    let state =
        |event: &str| client.change("PUT", &request(""), Some(&json!({"state_event": event})));
    match act {
        Act::Create(draft) => {
            let mut body = json!({
                "source_branch": draft.branch,
                "target_branch": draft.base,
                "title": if draft.draft {
                    format!("Draft: {}", draft.title)
                } else {
                    draft.title.clone()
                },
                "description": draft.body,
            });
            if !draft.source.eq_ignore_ascii_case(path) {
                // The request is made in the fork and names its target.
                let target = super::rest(client, "").map_err(Broken::Refused)?;
                body["target_project_id"] = target.get("id").cloned().unwrap_or_default();
            }
            let place = place(&draft.source, "/merge_requests");
            let answer = client.change("POST", &place, Some(&body))?;
            return Ok(answer.get("iid").and_then(Value::as_u64));
        }
        Act::Comment { body } => {
            client.change("POST", &request("/notes"), Some(&json!({"body": body})))
        }
        Act::Reply { thread: id, body } => {
            client.change("POST", &thread(id, "/notes"), Some(&json!({"body": body})))
        }
        Act::Resolve {
            thread: id,
            resolved,
        } => client.change("PUT", &thread(id, ""), Some(&json!({"resolved": resolved}))),
        Act::Rerun { repo, job } => {
            client.change("POST", &place(repo, &format!("/jobs/{job}/retry")), None)
        }
        Act::RerunFailed { repo, run } => client.change(
            "POST",
            &place(repo, &format!("/pipelines/{run}/retry")),
            None,
        ),
        Act::Ready => {
            let query = format!(
                "mutation{{mergeRequestSetDraft(input:{{projectPath:{},iid:\"{number}\",\
                 draft:false}}){{errors}}}}",
                quote(path)
            );
            let answer = client.change("POST", "graphql", Some(&json!({"query": query})))?;
            let errors = crate::github::list(&answer, "/data/mergeRequestSetDraft/errors");
            if let Some(error) = errors.first() {
                let text = crate::github::string(error, "");
                return Err(Broken::Refused(Problem::Refused(format!(
                    "GitLab said: {text}"
                ))));
            }
            Ok(answer)
        }
        Act::Close => state("close"),
        Act::Reopen => state("reopen"),
        Act::Merge(o) => client.change("PUT", &request("/merge"), Some(&order(o))),
        Act::Auto(o) => {
            let mut body = order(o);
            // The second name is for servers before 17.11.
            body["auto_merge"] = true.into();
            body["merge_when_pipeline_succeeds"] = true.into();
            client.change("PUT", &request("/merge"), Some(&body))
        }
        Act::CancelAuto { .. } => client.change(
            "POST",
            &request("/cancel_merge_when_pipeline_succeeds"),
            None,
        ),
    }
    .map(|_| None)
}
