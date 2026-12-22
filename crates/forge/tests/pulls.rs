//! One pull request in full, and changes to it that are sent once.
#![recursion_limit = "256"]
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use subline_forge::{
    Act, Client, Kind, Problem, Programs, Repo, Sent, Subject,
    act::{Draft, Order},
    change::{Outcome, Query, Role},
    pull::{Fate, Gate, Handle, Method},
};

struct Fake(tempfile::TempDir);

impl Fake {
    fn new(script: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["gh", "glab"] {
            fs::write(dir.path().join(name), script).unwrap();
        }
        Self(dir)
    }

    /// Answer calls whose arguments match a shell pattern. What a call gets
    /// on stdin is kept.
    fn answers(rules: &[(&str, &Value)]) -> Self {
        let fake = Self::new("");
        let mut script = String::from(
            "case \"$*\" in *'--input -'*) cat >> \"$FAKE_FORGE/sent\"; echo >> \"$FAKE_FORGE/sent\";; esac\n\
             case \"$*\" in\n",
        );
        for (i, (pattern, value)) in rules.iter().enumerate() {
            let file = fake.0.path().join(format!("{i}.json"));
            fs::write(&file, value.to_string()).unwrap();
            script += &format!("{pattern}) cat '{}';;\n", file.display());
        }
        script += "*) echo \"unexpected $*\" >&2; exit 1;;\nesac\n";
        for name in ["gh", "glab"] {
            fs::write(fake.0.path().join(name), &script).unwrap();
        }
        fake
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.path().join(name)).unwrap_or_default()
    }

    fn sent(&self) -> Vec<Value> {
        let sent = self.read("sent");
        let lines = sent.lines().filter(|l| !l.is_empty());
        lines.map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// Calls that change something.
    fn writes(&self) -> usize {
        let log = self.read("log");
        log.lines().filter(|l| l.contains("--method")).count()
    }

    fn client(&self, kind: Kind) -> Client {
        let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fake");
        Client {
            repo: Repo {
                kind,
                host: match kind {
                    Kind::GitHub => "github.com".into(),
                    Kind::GitLab => "gitlab.com".into(),
                },
                path: "o/r".into(),
            },
            explicit: true,
            programs: Programs {
                gh: fake.join("gh"),
                glab: fake.join("glab"),
                env: vec![("FAKE_FORGE".into(), self.0.path().into())],
            },
        }
    }
}

fn run(name: &str, id: u64, conclusion: Value, required: bool) -> Value {
    let status = if conclusion.is_null() {
        "IN_PROGRESS"
    } else {
        "COMPLETED"
    };
    json!({
        "__typename": "CheckRun", "databaseId": id, "name": name, "status": status,
        "conclusion": conclusion, "isRequired": required,
        "detailsUrl": format!("https://github.com/o/r/actions/runs/5/job/{id}"),
        "startedAt": "2026-12-22T09:00:00Z",
        "completedAt": if conclusion.is_null() { Value::Null } else { json!("2026-12-22T09:03:20Z") },
        "steps": {"nodes": [
            {"name": "Set up", "status": "COMPLETED", "conclusion": "SUCCESS",
             "startedAt": "2026-12-22T09:00:00Z", "completedAt": "2026-12-22T09:00:08Z"},
            {"name": "Run tests", "status": status, "conclusion": conclusion,
             "startedAt": "2026-12-22T09:00:08Z", "completedAt": "2026-12-22T09:03:20Z"}]},
        "checkSuite": {"app": {"slug": "github-actions"}, "workflowRun": {
            "databaseId": 5, "event": "pull_request", "workflow": {"name": "CI"}}}
    })
}

fn github(state: &str, merge: &str) -> Value {
    let page = json!({"hasPreviousPage": false});
    let comment = |id: &str, body: &str, day: u32| {
        json!({"id": id, "url": "https://github.com/c", "body": body,
               "createdAt": format!("2026-12-{day:02}T00:00:00Z"), "author": {"login": "ann"}})
    };
    let hunk = "@@ -1,9 +1,9 @@ fn main() {\n a\n b\n c\n d\n-old\n+new";
    json!({"data": {"viewer": {"login": "me"}, "repository": {
    "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": false,
    "viewerDefaultMergeMethod": "SQUASH", "deleteBranchOnMerge": true,
    "autoMergeAllowed": true, "viewerPermission": "WRITE",
    "pullRequest": {
        "number": 7, "title": "Fix it", "url": "https://github.com/o/r/pull/7",
        "state": state, "isDraft": false, "author": {"login": "me"},
        "headRefName": "fix", "headRefOid": "abc", "baseRefName": "main",
        "mergeable": "MERGEABLE", "reviewDecision": "REVIEW_REQUIRED",
        "updatedAt": "2026-12-22T09:24:02Z", "maintainerCanModify": false,
        "isCrossRepository": false, "headRepository": {"nameWithOwner": "o/r"},
        "baseRepository": {"nameWithOwner": "o/r"},
        "reviewThreads": {"nodes": [{"isResolved": false}]},
        "statusCheckRollup": {"state": "FAILURE", "contexts": {"totalCount": 0, "nodes": []}},
        "id": "PR_7", "body": "Why\u{1b}[31m", "additions": 12, "deletions": 3,
        "changedFiles": 2, "mergeStateStatus": merge, "viewerCanUpdate": true,
        "viewerCanClose": true, "viewerCanReopen": false, "viewerCanEnableAutoMerge": true,
        "autoMergeRequest": null, "isMergeQueueEnabled": false, "isInMergeQueue": false,
        "comments": {"pageInfo": page, "nodes": [comment("C2", "second", 20)]},
        "reviews": {"pageInfo": page, "nodes": [
            {"id": "R1", "url": "https://github.com/r", "body": "", "state": "APPROVED",
             "submittedAt": "2026-12-19T00:00:00Z", "author": {"login": "bob"}},
            {"id": "R2", "url": "https://github.com/r", "body": "", "state": "COMMENTED",
             "submittedAt": "2026-12-19T00:00:00Z", "author": {"login": "bob"}}]},
        "talks": {"pageInfo": page, "nodes": [
            {"id": "T1", "isResolved": false, "isOutdated": false, "path": "src/a.rs",
             "line": 5, "originalLine": 5, "startLine": null, "originalStartLine": null,
             "viewerCanReply": true, "viewerCanResolve": true, "viewerCanUnresolve": false,
             "resolvedBy": null, "first": {"nodes": [{"diffHunk": hunk}]},
             "comments": {"totalCount": 3, "nodes": [comment("C1", "why new?", 18)]}}]},
        "jobs": {"contexts": {"totalCount": 4, "nodes": [
            run("ok", 1, json!("SUCCESS"), true), run("slow", 2, Value::Null, true),
            run("test", 3, json!("FAILURE"), true),
            {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
             "targetUrl": "https://example.org", "createdAt": "2026-12-22T09:00:00Z",
             "isRequired": false}]}}
    }}}})
}

fn subject() -> Subject {
    Subject {
        number: 7,
        node: "PR_7".into(),
        said: vec![],
    }
}

#[test]
fn github_gives_jobs_threads_and_what_a_merge_needs() {
    let answer = github("OPEN", "BLOCKED");
    let fake = Fake::answers(&[("*graphql*", &answer)]);
    let pull = fake.client(Kind::GitHub).pull(7).unwrap();
    let jobs: Vec<_> = pull
        .jobs
        .iter()
        .map(|j| (j.name.as_str(), j.outcome))
        .collect();
    use Outcome::*;
    assert_eq!(
        jobs,
        [
            ("CI / test", Failed),
            ("CI / slow", Pending),
            ("CI / ok", Passed),
            ("deploy", Passed)
        ]
    );
    let test = &pull.jobs[0];
    assert_eq!(test.took(0), Some(200));
    assert_eq!(test.steps[1].outcome, Failed);
    assert!(test.reruns() && test.has_log() && !pull.jobs[1].has_log());
    assert!(pull.jobs[3].handle.is_none());
    assert_eq!(pull.job("test").unwrap().id, "3");
    assert_eq!(pull.job("3").unwrap().name, "CI / test");
    assert!(pull.job("ci").unwrap_err().contains("Several"));
    let thread = &pull.threads[0];
    assert_eq!(thread.code, [" c", " d", "-old", "+new"]);
    assert_eq!((thread.line, thread.hidden), (Some(5), 2));
    let said: Vec<_> = pull.remarks.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(said, ["R1", "C2"], "an empty review says nothing");
    assert_eq!(pull.body, "Why[31m");
    let merge = &pull.merge;
    assert_eq!(merge.gate, Gate::Shut);
    assert_eq!(merge.methods, [Method::Squash, Method::Merge]);
    assert_eq!((merge.branch, merge.auto), (Fate::Deleted, true));
    assert_eq!(merge.needs.len(), 4, "{:?}", merge.needs);
    assert!(merge.needs[1].starts_with("CI / test"));
}

fn gitlab_rules() -> Vec<(&'static str, Value)> {
    let position = json!({"new_path": "a", "old_path": "a", "new_line": 2, "old_line": null,
                          "head_sha": "abc"});
    let note = |id: u64, body: &str, more: Value| {
        let mut note = json!({"id": id, "body": body, "system": false,
            "author": {"username": "ann"}, "created_at": "2026-12-20T00:00:00.000Z",
            "resolvable": false});
        for (k, v) in more.as_object().unwrap() {
            note[k] = v.clone();
        }
        note
    };
    vec![
        (
            "*graphql*",
            json!({"data": {"currentUser": {"username": "me"}, "project": {"mergeRequest": {
                "iid": "7", "title": "Fix it", "webUrl": "https://gitlab.com/o/r/-/merge_requests/7",
                "state": "opened", "draft": false, "author": {"username": "me"},
                "sourceBranch": "fix", "targetBranch": "main", "sourceProject": {"fullPath": "me/r"},
                "project": {"fullPath": "o/r"}, "diffHeadSha": "abc", "conflicts": false,
                "detailedMergeStatus": "CI_STILL_RUNNING", "approved": true,
                "approvedBy": {"nodes": []}, "reviewers": {"nodes": []},
                "resolvableDiscussionsCount": 1, "resolvedDiscussionsCount": 0,
                "allowCollaboration": true, "updatedAt": "2026-12-22T09:24:02Z",
                "userPermissions": {"canMerge": true, "createNote": true, "updateMergeRequest": true},
                "diffStatsSummary": {"additions": 1, "deletions": 0, "fileCount": 1},
                "headPipeline": {"id": "gid://gitlab/Ci::Pipeline/90", "status": "RUNNING",
                    "path": "/me/r/-/pipelines/90", "finishedAt": null, "jobs": {"count": 2, "nodes": [
                    {"id": "gid://gitlab/Ci::Build/11", "name": "lint", "status": "FAILED",
                     "webPath": "/me/r/-/jobs/11", "allowFailure": true, "retried": false,
                     "startedAt": "2026-12-22T09:00:00Z", "finishedAt": "2026-12-22T09:00:10Z"},
                    {"id": "gid://gitlab/Ci::Build/12", "name": "test", "status": "RUNNING",
                     "webPath": "/me/r/-/jobs/12", "allowFailure": false, "retried": false,
                     "startedAt": "2026-12-22T09:00:00Z", "finishedAt": null}]}}
            }}}}),
        ),
        (
            "*discussions*",
            json!([
                {"id": "d0", "individual_note": true, "notes": [note(1, "hello", json!({}))]},
                {"id": "d1", "individual_note": false, "notes": [
                    note(2, "why?", json!({"position": position, "resolvable": true, "resolved": false})),
                    note(3, "changed", json!({"system": true}))]}]),
        ),
        (
            "*merge_requests/7",
            json!({"sha": "abc", "description": "Why", "detailed_merge_status": "ci_still_running",
                   "squash": false, "should_remove_source_branch": null,
                   "force_remove_source_branch": true, "merge_when_pipeline_succeeds": false}),
        ),
        (
            "*projects/o%2Fr",
            json!({"id": 44, "merge_method": "ff", "squash_option": "default_off",
                   "remove_source_branch_after_merge": false}),
        ),
    ]
}

#[test]
fn gitlab_gives_the_same_with_its_own_choices() {
    let rules = gitlab_rules();
    let rules: Vec<_> = rules.iter().map(|(p, v)| (*p, v)).collect();
    let fake = Fake::answers(&rules);
    let script = fake.read("glab");
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1,2 @@\n one\n+two\n";
    let diff = format!("case \"$*\" in *raw_diffs*) printf '%s' '{patch}'; exit;; esac\n{script}");
    fs::write(fake.0.path().join("glab"), diff).unwrap();
    let pull = fake.client(Kind::GitLab).pull(7).unwrap();
    assert_eq!(pull.jobs[0].name, "test");
    assert_eq!(pull.jobs[1].word, "failed, which is allowed");
    let handle = pull.jobs[0].handle.as_ref().unwrap();
    assert_eq!(
        (handle.repo.as_str(), handle.job, handle.run),
        ("me/r", 12, Some(90))
    );
    assert_eq!(pull.remarks.len(), 1);
    let thread = &pull.threads[0];
    assert_eq!(thread.code, [" one", "+two"]);
    assert_eq!((thread.remarks.len(), thread.can_resolve), (1, true));
    let merge = &pull.merge;
    assert_eq!(merge.needs, ["The pipeline to end"]);
    assert_eq!(merge.methods, [Method::Rebase, Method::Squash]);
    assert_eq!((merge.branch, merge.auto), (Fate::Choice(true), true));
}

#[test]
fn github_changes_carry_the_text_and_the_commit_the_user_saw() {
    let done = json!({"data": {"x": {"clientMutationId": null}}});
    let created = json!({"number": 8});
    let seen = github("OPEN", "CLEAN")["data"]["repository"]["pullRequest"].clone();
    let seen = json!({"data": {"w0": {"n": seen}}});
    let fake = Fake::answers(&[
        ("*issueOrPullRequest*", &seen),
        ("*graphql*", &done),
        ("*repos/o/r/pulls*", &created),
        ("*actions/jobs/3/rerun*", &json!({})),
    ]);
    let client = fake.client(Kind::GitHub);
    let send = |act: Act| client.act(&subject(), &act);
    // Longer than one argument of a program may be.
    let body = "\"quoted\" 한글\n".repeat(12_000);
    assert_eq!(send(Act::Comment { body: body.clone() }), Sent::Done(None));
    let order = Order {
        method: Method::Squash,
        head: "abc".into(),
        delete_branch: None,
        queue: false,
        base: "main".into(),
    };
    assert_eq!(send(Act::Merge(order.clone())), Sent::Done(None));
    let queued = Order {
        queue: true,
        ..order
    };
    assert_eq!(send(Act::Merge(queued)), Sent::Done(None));
    let draft = Draft {
        title: "T".into(),
        body: "B".into(),
        base: "main".into(),
        branch: "fix".into(),
        source: "me/r2".into(),
        draft: true,
    };
    assert_eq!(send(Act::Create(draft)), Sent::Done(Some(8)));
    let rerun = Act::Rerun {
        repo: "o/r".into(),
        job: 3,
    };
    assert_eq!(send(rerun), Sent::Done(None));
    let sent = fake.sent();
    assert_eq!(sent[0]["variables"]["input"]["body"], body.as_str());
    assert_eq!(sent[1]["variables"]["input"]["expectedHeadOid"], "abc");
    assert_eq!(sent[1]["variables"]["input"]["mergeMethod"], "SQUASH");
    assert!(sent[2]["query"].as_str().unwrap().contains("enqueue"));
    assert_eq!(sent[3]["head"], "me:fix");
    assert_eq!(
        (&sent[3]["head_repo"], &sent[3]["draft"]),
        (&json!("r2"), &json!(true))
    );
    assert_eq!(fake.writes(), 5);
}

#[test]
fn gitlab_changes_go_to_the_project_that_has_the_thing() {
    let made = json!({"iid": 9});
    let project = json!({"id": 44});
    let seen = gitlab_rules()[0].1["data"]["project"]["mergeRequest"].clone();
    let seen = json!({"data": {"project": {"mergeRequests": {"nodes": [seen]}}}});
    let fake = Fake::answers(&[
        ("*iids:*", &seen),
        ("*projects/me%2Fr/merge_requests*", &made),
        ("*projects/me%2Fr/jobs/12/retry*", &json!({})),
        ("*merge_requests/7/merge*", &json!({})),
        ("*discussions/d1*", &json!({})),
        ("*projects/o%2Fr", &project),
    ]);
    let client = fake.client(Kind::GitLab);
    let send = |act: Act| client.act(&subject(), &act);
    let draft = Draft {
        title: "T".into(),
        body: "B".into(),
        base: "main".into(),
        branch: "fix".into(),
        source: "me/r".into(),
        draft: true,
    };
    assert_eq!(send(Act::Create(draft)), Sent::Done(Some(9)));
    let rerun = Act::Rerun {
        repo: "me/r".into(),
        job: 12,
    };
    assert_eq!(send(rerun), Sent::Done(None));
    let order = Order {
        method: Method::Squash,
        head: "abc".into(),
        delete_branch: Some(false),
        queue: false,
        base: "main".into(),
    };
    assert_eq!(send(Act::Auto(order)), Sent::Done(None));
    let resolve = Act::Resolve {
        thread: "d1".into(),
        resolved: true,
    };
    assert_eq!(send(resolve), Sent::Done(None));
    let sent = fake.sent();
    assert_eq!(sent[0]["target_project_id"], 44);
    assert_eq!(sent[0]["title"], "Draft: T");
    assert_eq!(
        sent[1],
        json!({"sha": "abc", "squash": true, "should_remove_source_branch": false,
               "auto_merge": true, "merge_when_pipeline_succeeds": true})
    );
    assert_eq!(sent[2]["resolved"], true);
}

#[test]
fn a_refusal_says_why_and_is_not_looked_up() {
    for (kind, stdout, stderr, expected) in [
        (
            Kind::GitHub,
            r#"{"message":"Validation Failed","errors":[{"message":"A pull request already exists for o:fix."}]}"#,
            "gh: Validation Failed (HTTP 422)",
            "GitHub said: Validation Failed. A pull request already exists for o:fix.",
        ),
        (
            Kind::GitHub,
            r#"{"data":{"x":null},"errors":[{"message":"Head branch was modified"}]}"#,
            "gh: Head branch was modified",
            "GitHub said: Head branch was modified",
        ),
        (
            Kind::GitLab,
            r#"{"message":{"base":["is not allowed"]}}"#,
            "glab: 403 Forbidden (HTTP 403)",
            "GitLab said: is not allowed",
        ),
    ] {
        let fake = Fake::new(&format!("echo '{stdout}'; echo '{stderr}' >&2; exit 1"));
        let act = Act::Comment { body: "x".into() };
        let sent = fake.client(kind).act(&subject(), &act);
        assert_eq!(sent, Sent::Refused(Problem::Refused(expected.into())));
        assert_eq!(fake.read("log").lines().count(), 1);
    }
    // Nothing left this computer.
    let fake = Fake::new("echo 'dial tcp: lookup x: no such host' >&2; exit 1");
    let act = Act::Comment { body: "x".into() };
    let sent = fake.client(Kind::GitHub).act(&subject(), &act);
    assert!(matches!(sent, Sent::Refused(Problem::Network { .. })));
}

#[test]
fn a_change_is_sent_once_and_looked_up_when_the_connection_breaks() {
    let mut answer = github("OPEN", "CLEAN");
    let now = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    let now = String::from_utf8(now.stdout).unwrap();
    let said = |author: &str| {
        json!({"id": "N", "url": "https://github.com/c", "body": "Thanks",
               "createdAt": now.trim(), "author": {"login": author}})
    };
    let act = Act::Comment {
        body: "Thanks\n".into(),
    };
    for broken in [
        "echo 'Post \"https://api.github.com/graphql\": EOF' >&2; exit 1",
        "echo 'gh: HTTP 502' >&2; exit 1",
        "kill -9 $$",
    ] {
        for (author, expected) in [("me", true), ("eve", false)] {
            answer["data"]["repository"]["pullRequest"]["comments"]["nodes"] =
                json!([said(author)]);
            let fake = Fake::new("");
            let file = fake.0.path().join("answer");
            fs::write(&file, answer.to_string()).unwrap();
            let script = format!(
                "case \"$*\" in *--method*) {broken};; *) cat '{}';; esac",
                file.display()
            );
            fs::write(fake.0.path().join("gh"), script).unwrap();
            let sent = fake.client(Kind::GitHub).act(&subject(), &act);
            if expected {
                assert_eq!(sent, Sent::Done(None));
            } else {
                assert!(
                    matches!(sent, Sent::Unknown { looked: true, .. }),
                    "{sent:?}"
                );
            }
            assert_eq!(fake.writes(), 1, "never sent again");
        }
    }
    let fake = Fake::new("echo 'unexpected EOF' >&2; exit 1");
    let sent = fake.client(Kind::GitHub).act(&subject(), &act);
    assert!(matches!(sent, Sent::Unknown { looked: false, .. }));
    assert_eq!(fake.writes(), 1);
}

/// A service that answers reads with `answer` and breaks off at each change.
fn broken(answer: &Value, change: &str) -> Fake {
    let fake = Fake::new("");
    let file = fake.0.path().join("answer");
    fs::write(&file, answer.to_string()).unwrap();
    let script = format!(
        "case \"$*\" in *--method*) {change};; *) cat '{}';; esac",
        file.display()
    );
    for name in ["gh", "glab"] {
        fs::write(fake.0.path().join(name), &script).unwrap();
    }
    fake
}

const EOF: &str = "echo 'Post: unexpected EOF' >&2; exit 1";

fn squash() -> Order {
    Order {
        method: Method::Squash,
        head: "abc".into(),
        delete_branch: None,
        queue: false,
        base: "main".into(),
    }
}

#[test]
fn a_service_that_gave_up_may_still_have_done_it() {
    let said =
        "Something went wrong while executing your query. This may be the result of a timeout";
    let answer = json!({"data": null, "errors": [{"message": said}]});
    let change = format!("echo '{answer}'; echo 'gh: {said}' >&2; exit 1");
    let fake = broken(&github("OPEN", "CLEAN"), &change);
    let act = Act::Comment { body: "x".into() };
    let sent = fake.client(Kind::GitHub).act(&subject(), &act);
    assert!(
        matches!(sent, Sent::Unknown { looked: true, .. }),
        "{sent:?}"
    );
}

#[test]
fn an_earlier_comment_with_the_same_words_is_not_the_lost_one() {
    let mut answer = github("OPEN", "CLEAN");
    let now = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    let now = String::from_utf8(now.stdout).unwrap();
    answer["data"]["repository"]["pullRequest"]["comments"]["nodes"] = json!([
        {"id": "C9", "url": "https://github.com/c", "body": "LGTM", "createdAt": now.trim(),
         "author": {"login": "me"}}]);
    let fake = broken(&answer, EOF);
    let client = fake.client(Kind::GitHub);
    let before = Subject::of(&client.pull(7).unwrap());
    assert_eq!(before.said, ["C9"]);
    let act = Act::Comment {
        body: "LGTM".into(),
    };
    let sent = client.act(&before, &act);
    assert!(
        matches!(sent, Sent::Unknown { looked: true, .. }),
        "{sent:?}"
    );
    assert_eq!(client.act(&subject(), &act), Sent::Done(None));
}

#[test]
fn a_merge_goes_only_into_the_branch_the_user_saw() {
    let mut node = github("OPEN", "CLEAN")["data"]["repository"]["pullRequest"].clone();
    node["baseRefName"] = json!("release");
    let fake = broken(&json!({"data": {"w0": {"n": node}}}), EOF);
    for act in [Act::Merge(squash()), Act::Auto(squash())] {
        let sent = fake.client(Kind::GitHub).act(&subject(), &act);
        let Sent::Refused(problem) = sent else {
            panic!("{sent:?}")
        };
        assert!(
            problem
                .message()
                .contains("into release now, not into main")
        );
    }
    assert_eq!(fake.writes(), 0);
}

#[test]
fn a_lost_merge_that_only_waits_is_not_called_merged() {
    let mut answer = github("OPEN", "BLOCKED");
    let node = &mut answer["data"]["repository"]["pullRequest"];
    node["autoMergeRequest"] = json!({"mergeMethod": "SQUASH"});
    let seen = node.clone();
    answer["data"]["w0"] = json!({"n": seen});
    let fake = broken(&answer, EOF);
    let client = fake.client(Kind::GitHub);
    let sent = client.act(&subject(), &Act::Merge(squash()));
    assert!(
        matches!(sent, Sent::Unknown { looked: true, .. }),
        "{sent:?}"
    );
    assert_eq!(
        client.act(&subject(), &Act::Auto(squash())),
        Sent::Done(None)
    );
}

#[test]
fn a_lost_new_pull_request_is_found_in_other_spelling() {
    let draft = Draft {
        title: "Fix it".into(),
        body: String::new(),
        base: "main".into(),
        branch: "fix".into(),
        source: "O/R".into(),
        draft: true,
    };
    let node = github("OPEN", "CLEAN")["data"]["repository"]["pullRequest"].clone();
    let answer = json!({"data": {"repository": {"nameWithOwner": "o/r", "w0": {"nodes": [node]}}}});
    let act = Act::Create(draft.clone());
    let sent = broken(&answer, EOF)
        .client(Kind::GitHub)
        .act(&subject(), &act);
    assert_eq!(sent, Sent::Done(Some(7)));
    let mut node = gitlab_rules()[0].1["data"]["project"]["mergeRequest"].clone();
    node["title"] = json!("Draft: Fix it");
    let answer = json!({"data": {"project": {"mergeRequests": {"nodes": [node]}}}});
    let act = Act::Create(Draft {
        source: "me/r".into(),
        ..draft
    });
    let sent = broken(&answer, EOF)
        .client(Kind::GitLab)
        .act(&subject(), &act);
    assert_eq!(sent, Sent::Done(Some(7)));
}

#[test]
fn what_the_repository_does_not_allow_is_absent() {
    let mut answer = github("OPEN", "CLEAN");
    let read = |answer: &Value| broken(answer, EOF).client(Kind::GitHub).pull(7).unwrap();
    assert!(read(&answer).rights.rerun);
    // Waiting for its checks is not being in the queue.
    let node = &mut answer["data"]["repository"]["pullRequest"];
    node["autoMergeRequest"] = json!({"mergeMethod": "SQUASH"});
    node["isMergeQueueEnabled"] = json!(true);
    node["headRepository"]["nameWithOwner"] = json!("me/r");
    node["jobs"]["contexts"]["nodes"][0]["steps"]["totalCount"] = json!(10_000);
    let pull = read(&answer);
    assert!(pull.merge.waiting && pull.merge.queue && !pull.merge.queued);
    assert_eq!(pull.merge.branch, Fate::Stays, "a fork keeps its branch");
    assert!(pull.jobs.iter().any(|j| j.more_steps == 9998));
    answer["data"]["repository"]["viewerPermission"] = json!("READ");
    answer["data"]["repository"]["pullRequest"]["locked"] = json!(true);
    let pull = read(&answer);
    assert!(!pull.rights.rerun && !pull.rights.comment && pull.merge.methods.is_empty());
    answer["data"]["repository"]["viewerPermission"] = json!("ADMIN");
    assert!(read(&answer).rights.comment);
    answer["data"]["repository"]["isArchived"] = json!(true);
    let pull = read(&answer);
    assert!(!pull.rights.rerun && !pull.rights.comment && pull.merge.methods.is_empty());
}

#[test]
fn lists_logs_and_diffs_name_what_they_want() {
    let row = github("OPEN", "CLEAN")["data"]["repository"]["pullRequest"].clone();
    let found = json!({"data": {"search": {"nodes": [row, {}]}}});
    let fake = Fake::answers(&[("*search*", &found)]);
    let query = Query {
        role: Role::Reviewer,
        words: "crash".into(),
        ..Query::default()
    };
    let client = fake.client(Kind::GitHub);
    let rows = client.pulls(&["o/r".into(), "o/s".into()], &query).unwrap();
    assert_eq!(rows.len(), 1);
    let log = fake.read("log");
    for part in [
        "repo:o/r repo:o/s",
        "is:open",
        "review-requested:@me",
        "crash",
    ] {
        assert!(log.contains(part), "{part} in {log}");
    }
    let fake = Fake::new("printf 'one\\n##[error]bad\\n'");
    let handle = Handle {
        repo: "o/r".into(),
        job: 3,
        run: None,
    };
    let log = fake.client(Kind::GitHub).log(&handle).unwrap();
    assert_eq!((log.lines.len(), log.failure), (2, Some(1)));
    assert!(fake.read("log").contains("repos/o/r/actions/jobs/3/logs"));
    let fake = Fake::new("echo 'gh: Sorry, the diff exceeded the maximum (HTTP 406)' >&2; exit 1");
    let problem = fake.client(Kind::GitHub).diff(7).unwrap_err();
    assert!(problem.message().contains("Create a worktree"), "{problem}");
}
