//! Requests and answers of both services, in the shapes their programs print.
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use subline_forge::{
    Client, Item, Kind, Problem, Programs, Reference, Repo, Want,
    change::{Outcome, Review, State},
    issue::Query,
    status,
};

struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["gh", "glab"] {
            fs::write(dir.path().join(name), "echo unexpected >&2; exit 1").unwrap();
        }
        Self { dir }
    }

    /// Answer calls whose arguments match a shell pattern, the first first.
    fn answer(&self, program: &str, rules: &[(&str, &Value)]) {
        let mut script = String::from("case \"$*\" in\n");
        for (i, (pattern, value)) in rules.iter().enumerate() {
            let file = self.dir.path().join(format!("{program}-{i}.json"));
            fs::write(&file, value.to_string()).unwrap();
            script += &format!("{pattern}) cat '{}';;\n", file.display());
        }
        script += "*) echo unexpected >&2; exit 1;;\nesac\n";
        self.script(program, &script);
    }

    fn script(&self, program: &str, script: &str) {
        fs::write(self.dir.path().join(program), script).unwrap();
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    fn programs(&self) -> Programs {
        let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fake");
        Programs {
            gh: fake.join("gh"),
            glab: fake.join("glab"),
            env: vec![("FAKE_FORGE".into(), self.dir.path().into())],
        }
    }

    fn client(&self, kind: Kind, path: &str) -> Client {
        let host = match kind {
            Kind::GitHub => "github.com",
            Kind::GitLab => "gitlab.com",
        };
        Client {
            repo: Repo {
                kind,
                host: host.into(),
                path: path.into(),
            },
            explicit: true,
            programs: self.programs(),
        }
    }
}

fn check(name: &str, id: u64, status: &str, conclusion: Value, started: &str) -> Value {
    json!({
        "__typename": "CheckRun", "databaseId": id, "name": name,
        "status": status, "conclusion": conclusion,
        "detailsUrl": format!("https://github.com/o/r/actions/runs/1/job/{id}"),
        "startedAt": started, "completedAt": "2026-12-22T09:19:21Z",
        "checkSuite": {"workflowRun": {"event": "pull_request", "workflow": {"name": "CI"}}}
    })
}

fn pull(number: u64, branch: &str, source: &str) -> Value {
    json!({
        "number": number, "title": "Fix \u{1b}[31mthe crash",
        "url": format!("https://github.com/o/r/pull/{number}"),
        "state": "OPEN", "isDraft": false, "author": {"login": "ann"},
        "headRefName": branch, "headRefOid": "86b8c80bebfa293508d737442b09a2d8c0607c6f",
        "baseRefName": "main", "mergeable": "CONFLICTING",
        "reviewDecision": "CHANGES_REQUESTED", "updatedAt": "2026-12-22T09:24:02Z",
        "maintainerCanModify": false, "isCrossRepository": source != "o/r",
        "headRepository": {"nameWithOwner": source},
        "baseRepository": {"nameWithOwner": "o/r"},
        "reviewThreads": {"nodes": [{"isResolved": false}, {"isResolved": true}]},
        "statusCheckRollup": {"state": "FAILURE", "contexts": {"totalCount": 5, "nodes": [
            check("test", 1, "COMPLETED", json!("FAILURE"), "2026-12-22T08:00:00Z"),
            check("test", 2, "COMPLETED", json!("SUCCESS"), "2026-12-22T09:00:00Z"),
            check("lint", 3, "COMPLETED", json!("TIMED_OUT"), "2026-12-22T09:00:00Z"),
            check("slow", 4, "IN_PROGRESS", Value::Null, "2026-12-22T09:00:00Z"),
            {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
             "targetUrl": "javascript:alert(1)", "createdAt": "2026-12-22T09:00:00Z"}
        ]}}
    })
}

#[test]
fn github_answers_for_many_branches_in_one_request() {
    let fake = Fake::new();
    let answer = json!({"data": {
        "rateLimit": {"remaining": 4000, "resetAt": "2026-12-22T10:00:00Z"},
        "repository": {
            "nameWithOwner": "me/renamed",
            "w0": {"nodes": [pull(7, "fix", "me/r")]},
            "w1": {"nodes": []},
            "parent": {"w0": {"nodes": [pull(9, "fix", "o/r")]}, "w1": {"nodes": []}}
        },
        "w2": {"n": {}},
        "w3": {"n": pull(12, "other", "o/r")}
    }, "errors": [{"type": "NOT_FOUND", "message": "no such number"}]});
    fake.answer("gh", &[("*'headRefName:\"fix\"'*", &answer)]);
    // gh prints the data and still fails when a part of it is missing.
    let script = fs::read_to_string(fake.dir.path().join("gh")).unwrap();
    fake.script("gh", &format!("{script}\nexit 1"));
    let number = |number| Want::Number {
        repo: "o/r".into(),
        number,
    };
    let wants = [
        Want::Branch("fix".into()),
        Want::Branch("none\"}".into()),
        number(3),
        number(12),
    ];
    let answers = fake.client(Kind::GitHub, "me/r").changes(&wants).unwrap();
    let numbers = |i: usize| -> Vec<u64> { answers.changes[i].iter().map(|c| c.number).collect() };
    assert_eq!(numbers(0), [7, 9]);
    assert!(numbers(1).is_empty() && numbers(2).is_empty());
    assert_eq!(numbers(3), [12]);
    assert_eq!(answers.remaining.unwrap().0, 4000);
    assert_eq!(answers.name.as_deref(), Some("me/renamed"));
    let change = &answers.changes[0][0];
    assert_eq!(change.title, "Fix [31mthe crash");
    assert_eq!(change.conflict, Some(true));
    assert_eq!(change.review, Review::ChangesRequested);
    assert_eq!(change.unresolved, 1);
    assert!(!change.editable);
    // The newer attempt of "test" replaces the one that failed.
    let checks = &change.checks;
    assert_eq!((checks.total, checks.pending), (4, 1));
    assert_eq!(checks.outcome, Some(Outcome::Failed));
    assert_eq!(checks.failing.len(), 1);
    assert_eq!(checks.failing[0].name, "CI / lint");
    let log = fake.log();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains(r#"headRefName:"none\"}""#), "{log}");
}

#[test]
fn github_reasons_for_a_missing_repository_are_kept() {
    let fake = Fake::new();
    let client = fake.client(Kind::GitHub, "o/r");
    let wants = [Want::Branch("a".into())];
    for (message, code) in [
        (
            "Could not resolve to a Repository with the name 'o/r'.",
            "no_access",
        ),
        (
            "Resource protected by organization SAML enforcement.",
            "sign_on_required",
        ),
    ] {
        let answer = json!({
            "data": {"rateLimit": {"remaining": 1, "resetAt": ""}, "repository": null},
            "errors": [{"message": message}]
        });
        fake.answer("gh", &[("*", &answer)]);
        assert_eq!(client.changes(&wants).unwrap_err().code(), code);
    }
    let limited = json!({"errors": [{"type": "RATE_LIMITED",
        "message": "API rate limit exceeded for user ID 1."}]});
    fake.answer("gh", &[("*", &limited)]);
    assert_eq!(client.changes(&wants).unwrap_err().code(), "rate_limit");
}

#[test]
fn github_lists_and_shows_issues_through_its_own_commands() {
    let fake = Fake::new();
    let issue = json!({
        "number": 12, "title": "Crash", "url": "https://github.com/o/r/issues/12",
        "state": "OPEN", "author": {"login": "ann", "is_bot": false, "name": "Ann"},
        "labels": [{"id": "L", "name": "bug", "description": "", "color": "d73a4a"}],
        "assignees": [{"id": "U", "login": "bob", "name": ""}],
        "updatedAt": "2026-12-21T21:42:45Z"
    });
    let mut whole = issue.clone();
    whole["body"] = json!("one\r\ntwo\u{1b}]0;x\u{7}");
    whole["comments"] = json!([{"id": "IC", "author": {"login": "eve"}, "body": "hi",
        "createdAt": "2026-12-21T21:42:45Z", "url": "https://github.com/o/r/issues/12#1"}]);
    fake.answer(
        "gh",
        &[
            ("'issue list '*", &json!([issue])),
            ("'issue view 12 '*", &whole),
        ],
    );
    let client = fake.client(Kind::GitHub, "o/r");
    let query = Query::default().search("crash label:\"needs work\" assignee:me is:all");
    let found = client.issues(&query).unwrap();
    assert_eq!((found[0].number, found[0].open), (12, true));
    assert_eq!(
        (&found[0].labels[0][..], &found[0].assignees[0][..]),
        ("bug", "bob")
    );
    let shown = client.issue(12).unwrap();
    assert_eq!(shown.body, "one\ntwo]0;x");
    assert_eq!(shown.comments[0].author, "eve");
    let log = fake.log();
    for part in [
        "--repo=github.com/o/r",
        "--state=all",
        "--assignee=@me",
        "--label=\"needs work\"",
        "--search=crash",
    ] {
        assert!(log.contains(part), "{part} in {log}");
    }
}

#[test]
fn github_reads_back_a_conversation_and_dates_line_comments_by_their_review() {
    let fake = Fake::new();
    let comment = |id: &str, at: &str| {
        json!({"id": id, "url": "https://github.com/c", "body": id,
               "createdAt": at, "author": {"login": "ann"}})
    };
    let mut first = pull(7, "fix", "o/r");
    first["comments"] = json!({
        "pageInfo": {"hasPreviousPage": true, "startCursor": "older"},
        "nodes": [comment("c2", "2026-12-22T09:00:00Z")]
    });
    first["reviews"] = json!({
        "pageInfo": {"hasPreviousPage": false, "startCursor": "r"},
        "nodes": [
            {"id": "r1", "url": "https://github.com/r1", "body": "", "state": "COMMENTED",
             "submittedAt": "2026-12-22T09:30:00Z", "author": {"login": "bob"},
             "comments": {"totalCount": 1, "nodes": [{"id": "l1", "url": "https://github.com/l1",
                "body": "rename", "path": "src/a.rs", "line": null, "originalLine": 4}]}},
            {"id": "r2", "url": "https://github.com/r2", "body": "", "state": "APPROVED",
             "submittedAt": "2026-12-22T09:40:00Z", "author": {"login": "me"},
             "comments": {"totalCount": 0, "nodes": []}},
            {"id": "draft", "url": "https://github.com/r3", "body": "x", "state": "PENDING",
             "submittedAt": null, "author": {"login": "me"},
             "comments": {"totalCount": 0, "nodes": []}}
        ]
    });
    let second = json!({"comments": {
        "pageInfo": {"hasPreviousPage": true, "startCursor": "oldest"},
        "nodes": [comment("c1", "2026-12-01T09:00:00Z")]
    }});
    let wrap = |pull: Value| json!({"data": {"viewer": {"login": "me"}, "repository": {"pullRequest": pull}}});
    fake.answer(
        "gh",
        &[("*'before:\"older\"'*", &wrap(second)), ("*", &wrap(first))],
    );
    let client = fake.client(Kind::GitHub, "o/r");
    let since = subline_forge::clock::parse("2026-12-10T00:00:00Z").unwrap();
    let found = client.conversation(7, since).unwrap();
    let ids: Vec<_> = found.posts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["c1", "c2", "l1", "r2"]);
    assert_eq!(found.posts[2].line, Some(4));
    assert_eq!(found.posts[3].verdict, Some(Review::Approved));
    assert!(found.posts[3].own && !found.posts[2].own);
    assert!(!found.incomplete);
    assert_eq!(fake.log().lines().count(), 2);
}

#[test]
fn a_number_is_an_issue_or_a_pull_request() {
    let fake = Fake::new();
    let client = fake.client(Kind::GitHub, "o/r");
    let node = |node: Value| json!({"data": {"repository": {"n": node}}});
    let issue = json!({"__typename": "Issue", "number": 5, "title": "Crash", "state": "OPEN",
        "url": "https://github.com/o/r/issues/5", "updatedAt": "2026-12-22T09:24:02Z",
        "author": {"login": "ann"}});
    fake.answer("gh", &[("*", &node(issue))]);
    let found = client.item(&Reference::Number(5)).unwrap();
    assert!(matches!(found, Item::Issue(i) if i.title == "Crash"));
    let missing = client.item(&Reference::Pull(5)).unwrap_err();
    assert_eq!(missing, Problem::NotFound("o/r#5".into()));
    let mut change = pull(7, "fix", "o/r");
    change["__typename"] = json!("PullRequest");
    fake.answer("gh", &[("*", &node(change))]);
    let found = client.item(&Reference::Number(7)).unwrap();
    assert!(matches!(found, Item::Pull(c) if c.state == State::Open));
}

fn merge_request(number: u64, branch: &str) -> Value {
    json!({
        "iid": number.to_string(), "title": "Fix",
        "webUrl": format!("https://gitlab.com/g/s/r/-/merge_requests/{number}"),
        "state": "opened", "draft": true, "author": {"username": "ann"},
        "sourceBranch": branch, "targetBranch": "main",
        "sourceProject": {"fullPath": "me/r"}, "project": {"fullPath": "g/s/r"},
        "diffHeadSha": "abc", "conflicts": false, "detailedMergeStatus": "NOT_APPROVED",
        "approved": false, "approvedBy": {"nodes": []},
        "reviewers": {"nodes": [{"mergeRequestInteraction": {"reviewState": "UNREVIEWED"}}]},
        "resolvableDiscussionsCount": 3, "resolvedDiscussionsCount": 1,
        "allowCollaboration": true, "updatedAt": "2026-12-22T09:24:02Z",
        "headPipeline": {"id": "gid://gitlab/Ci::Pipeline/1", "status": "FAILED",
            "path": "/g/s/r/-/pipelines/1", "finishedAt": "2026-12-22T09:24:02Z",
            "jobs": {"nodes": [
                {"id": "j1", "name": "test", "status": "FAILED", "webPath": "/g/s/r/-/jobs/1",
                 "allowFailure": false, "finishedAt": null, "retried": true},
                {"id": "j2", "name": "test", "status": "FAILED", "webPath": "/g/s/r/-/jobs/2",
                 "allowFailure": false, "finishedAt": null, "retried": false},
                {"id": "j3", "name": "style", "status": "FAILED", "webPath": "/g/s/r/-/jobs/3",
                 "allowFailure": true, "finishedAt": null, "retried": false},
                {"id": "j4", "name": "deploy", "status": "MANUAL", "webPath": null,
                 "allowFailure": false, "finishedAt": null, "retried": false}]}}
    })
}

#[test]
fn gitlab_answers_for_branches_and_linked_numbers() {
    let fake = Fake::new();
    let project = |nodes: Value| json!({"data": {"project": {"mergeRequests": {"nodes": nodes}}}});
    fake.answer(
        "glab",
        &[
            (
                "*sourceBranches*",
                &project(json!([merge_request(3, "fix"), merge_request(2, "fix")])),
            ),
            ("*iids*", &project(json!([merge_request(9, "x")]))),
        ],
    );
    let wants = [
        Want::Branch("fix".into()),
        Want::Branch("none".into()),
        Want::Number {
            repo: "g/other".into(),
            number: 9,
        },
    ];
    let answers = fake.client(Kind::GitLab, "g/s/r").changes(&wants).unwrap();
    assert_eq!(answers.changes[0].len(), 2);
    assert!(answers.changes[1].is_empty());
    assert_eq!(answers.changes[2][0].number, 9);
    let change = &answers.changes[0][0];
    assert_eq!(change.state, State::Draft);
    assert_eq!(change.review, Review::Required);
    assert_eq!((change.unresolved, change.editable), (2, true));
    assert_eq!(change.checks.total, 3);
    assert_eq!(change.checks.pending, 0);
    let failing: Vec<_> = change
        .checks
        .failing
        .iter()
        .map(|c| c.url.as_str())
        .collect();
    assert_eq!(failing, ["https://gitlab.com/g/s/r/-/jobs/2"]);
    assert_eq!(fake.log().lines().count(), 2);
}

#[test]
fn gitlab_issues_come_from_its_rest_interface() {
    let fake = Fake::new();
    let issue = json!({"iid": 4, "title": "Crash", "state": "opened", "description": "a\tb",
        "web_url": "https://gitlab.com/g/r/-/issues/4", "labels": ["bug"],
        "author": {"username": "ann"}, "assignees": [{"username": "bob"}],
        "updated_at": "2026-12-22T09:24:02.123Z"});
    let notes = json!([
        {"id": 2, "body": "second", "system": false, "author": {"username": "eve"},
         "created_at": "2026-12-22T09:24:02.123Z"},
        {"id": 1, "body": "changed the label", "system": true, "author": {"username": "eve"},
         "created_at": "2026-12-22T09:24:01.123Z"}
    ]);
    fake.answer(
        "glab",
        &[
            ("*'/issues/4/notes?'*", &notes),
            ("*'/issues/4'", &issue),
            ("*'/issues?'*", &json!([issue])),
        ],
    );
    let client = fake.client(Kind::GitLab, "g/s/r");
    let query = Query::default().search("a&b label:x label:\"y z\" author:ann assignee:bob");
    let found = client.issues(&query).unwrap();
    assert_eq!((found[0].number, found[0].body.as_str()), (4, ""));
    let shown = client.issue(4).unwrap();
    assert_eq!(shown.body, "a    b");
    assert_eq!(shown.comments.len(), 1);
    assert_eq!(
        shown.comments[0].url,
        "https://gitlab.com/g/r/-/issues/4#note_2"
    );
    let log = fake.log();
    let place = "projects/g%2Fs%2Fr/issues?order_by=updated_at&per_page=50&state=opened\
                 &assignee_username=bob&author_username=ann&labels=x%2Cy%20z&search=a%26b";
    assert!(log.contains(place), "{log}");
}

#[test]
fn gitlab_conversations_leave_out_what_the_system_wrote() {
    let fake = Fake::new();
    let mut request = merge_request(3, "fix");
    request["notes"] = json!({"pageInfo": {"hasPreviousPage": false, "startCursor": "a"},
    "nodes": [
        {"id": "n2", "body": "rename", "url": "https://gitlab.com/n2", "system": false,
         "createdAt": "2026-12-22T09:24:02Z", "author": {"username": "me"},
         "position": {"newPath": "src/a.rs", "oldPath": "src/a.rs",
                      "newLine": null, "oldLine": 8}},
        {"id": "n1", "body": "added 1 commit", "url": "https://gitlab.com/n1",
         "system": true, "createdAt": "2026-12-22T09:00:00Z",
         "author": {"username": "ann"}, "position": null}
    ]});
    let answer = json!({"data": {"currentUser": {"username": "me"},
        "project": {"mergeRequest": request}}});
    fake.answer("glab", &[("*", &answer)]);
    let found = fake
        .client(Kind::GitLab, "g/s/r")
        .conversation(3, 0)
        .unwrap();
    assert_eq!(found.posts.len(), 1);
    let post = &found.posts[0];
    assert_eq!(
        (post.path.as_deref(), post.line, post.own),
        (Some("src/a.rs"), Some(8), true)
    );
}

#[test]
fn gitlab_on_a_port_is_reached_through_the_variable() {
    let fake = Fake::new();
    // glab refuses --hostname with a port.
    fake.script(
        "glab",
        "case \"$*\" in *--hostname*) echo 'error parsing --hostname: invalid hostname.' >&2; exit 1;; esac
         [ \"$GITLAB_HOST\" = git.example.net:8443 ] && echo '[]'",
    );
    let mut client = fake.client(Kind::GitLab, "g/r");
    client.repo.host = "git.example.net:8443".into();
    assert_eq!(client.issues(&Query::default()).unwrap(), []);
}

#[test]
fn a_fork_stands_for_its_parent_and_status_explains_a_wrong_account() {
    let fake = Fake::new();
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| subline_forge::local::read(root.path(), args).unwrap();
    git(&["init", "-q"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://user:secret@github.com/fork-test/r.git",
    ]);
    let auth = "*'auth status'*) echo '  ✓ Logged in to github.com account home (keyring)';\
                echo '  - Active account: true';\
                echo '  ✓ Logged in to github.com account work (keyring)';\
                echo '  - Active account: false';;";
    let parent = r#"{"data":{"repository":{"parent":{"nameWithOwner":"o/r"}}}}"#;
    fake.script(
        "gh",
        &format!("case \"$*\" in {auth} *) echo '{parent}';; esac"),
    );
    let found = status::check(root.path(), &fake.programs());
    assert_eq!(found.problem, None);
    assert_eq!(found.repo.unwrap().path, "o/r");
    assert_eq!(found.found.as_deref(), Some("fork-test/r"));
    let remote = ("origin".into(), "github.com/fork-test/r".into(), true);
    assert_eq!(found.remotes, [remote]);

    let refused = "*) echo \"gh: Could not resolve to a Repository with the name\" >&2; exit 1;;";
    fake.script("gh", &format!("case \"$*\" in {auth} {refused} esac"));
    let found = status::check(root.path(), &fake.programs());
    let fix = found.problem.unwrap().fix().unwrap();
    assert_eq!(fix, "gh auth switch --hostname github.com --user work");
}

#[test]
fn a_private_host_is_recognised_by_the_program_that_is_logged_in() {
    let fake = Fake::new();
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| subline_forge::local::read(root.path(), args).unwrap();
    git(&["init", "-q"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://code.example.net/g/s/r.git",
    ]);
    // The real words of glab without a network, then of gh about a stranger.
    fake.script(
        "glab",
        "echo '  x code.example.net: API call failed: dial tcp: no such host' >&2; exit 1",
    );
    fake.script(
        "gh",
        "echo 'You are not logged into any accounts on code.example.net' >&2; exit 1",
    );
    let client = Client::open(root.path(), &fake.programs()).unwrap();
    assert_eq!(client.repo.kind, Kind::GitLab);
    assert_eq!(client.repo.to_string(), "code.example.net/g/s/r");
    let log = fake.log();
    assert!(
        log.contains("gh auth status --hostname code.example.net"),
        "{log}"
    );
}
