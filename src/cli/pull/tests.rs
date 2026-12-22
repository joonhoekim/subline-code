use super::*;
use serde_json::Value;
use std::{cell::Cell, fs};
use subline_forge::{Kind, Programs, Repo};

struct Fake(tempfile::TempDir);

impl Fake {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn answer(&self, pull: &Value) {
        let answer = json!({"data": {"viewer": {"login": "me"},
            "repository": {"pullRequest": pull}}});
        self.script(&format!("cat <<'END'\n{answer}\nEND\n"));
    }

    fn script(&self, text: &str) {
        fs::write(self.0.path().join("gh"), text).unwrap();
    }

    fn client(&self) -> Client {
        Client {
            repo: Repo {
                kind: Kind::GitHub,
                host: "github.com".into(),
                path: "o/r".into(),
            },
            explicit: true,
            programs: Programs {
                gh: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/gh"),
                env: vec![("FAKE_FORGE".into(), self.0.path().into())],
                ..Programs::default()
            },
        }
    }
}

fn pull(state: &str, comments: &[(&str, u64)]) -> Value {
    let page = json!({"hasPreviousPage": false, "startCursor": "x"});
    let comments: Vec<_> = comments
        .iter()
        .map(|(id, day)| {
            json!({"id": id, "url": "https://github.com/c", "body": format!("{id}\nmore"),
                   "createdAt": format!("2026-01-{day:02}T00:00:00Z"),
                   "author": {"login": "ann"}})
        })
        .collect();
    json!({
        "number": 7, "title": "t", "url": "https://github.com/o/r/pull/7",
        "state": state, "isDraft": false, "author": {"login": "a"},
        "headRefName": "topic", "headRefOid": "abc", "baseRefName": "main",
        "mergeable": "MERGEABLE", "reviewDecision": null,
        "updatedAt": "2026-01-01T00:00:00Z", "maintainerCanModify": false,
        "isCrossRepository": false, "headRepository": {"nameWithOwner": "o/r"},
        "baseRepository": {"nameWithOwner": "o/r"},
        "reviewThreads": {"nodes": []},
        "statusCheckRollup": {"state": "PENDING", "contexts": {"totalCount": 1, "nodes": [
            {"__typename": "StatusContext", "context": "ci", "state": "PENDING",
             "targetUrl": "", "createdAt": "2026-01-01T00:00:00Z"}]}},
        "comments": {"pageInfo": page, "nodes": comments},
        "reviews": {"pageInfo": page, "nodes": []}
    })
}

fn watch(until: Until, after: Option<&str>) -> Watch {
    Watch {
        until,
        timeout: Some(Duration::from_secs(600)),
        after: after.map(str::to_owned),
        as_json: true,
    }
}

/// Run with a clock that only the pauses move. `change` runs at each pause.
fn run(watch: &Watch, fake: &Fake, change: impl Fn(u32)) -> Result<Vec<Value>> {
    let clock = Cell::new(Duration::ZERO);
    let mut out = vec![];
    let mut count = 0;
    watch.run(
        &fake.client(),
        7,
        &mut out,
        || clock.get(),
        |wait| {
            clock.set(clock.get() + wait);
            count += 1;
            change(count);
        },
    )?;
    let text = String::from_utf8(out).unwrap();
    Ok(text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect())
}

fn kinds(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|l| l["event"].as_str().unwrap()).collect()
}

#[test]
fn it_waits_for_the_event_and_a_cursor_continues_without_gap_or_repeat() {
    let fake = Fake::new();
    fake.answer(&pull("OPEN", &[("c1", 1)]));
    let first = run(&watch(Until::Review, None), &fake, |n| {
        if n == 2 {
            fake.answer(&pull("OPEN", &[("c1", 1), ("c2", 2)]));
        }
    });
    // Comments that were there before do not count, old ones included.
    let first = first.unwrap();
    assert_eq!(kinds(&first), ["end"], "a comment from last January is old");
    let start = run(&watch(Until::Review, Some("start")), &fake, |_| {}).unwrap();
    assert_eq!(kinds(&start), ["comment", "comment", "end"]);
    assert_eq!(start[0]["untrusted_text"], "c1\nmore");
    let cursor = start[2]["cursor"].as_str().unwrap();
    let next = run(&watch(Until::Review, Some(cursor)), &fake, |n| {
        if n == 1 {
            fake.answer(&pull("OPEN", &[("c1", 1), ("c2", 2), ("c3", 3)]));
        }
    });
    let next = next.unwrap();
    assert_eq!(kinds(&next), ["comment", "end"]);
    assert_eq!(next[0]["untrusted_text"], "c3\nmore");
    assert_eq!(next[1]["timed_out"], false);
}

#[test]
fn a_merge_ends_every_wait_and_a_lost_network_does_not() {
    let fake = Fake::new();
    fake.answer(&pull("OPEN", &[]));
    let lines = run(&watch(Until::Checks, None), &fake, |n| match n {
        1 => fake.script("echo 'error connecting to api.github.com' >&2; exit 1"),
        2 => fake.answer(&pull("MERGED", &[])),
        _ => {}
    });
    assert_eq!(kinds(&lines.unwrap()), ["merged", "end"]);
    fake.answer(&pull("OPEN", &[]));
    let lines = run(&watch(Until::Any, Some("now")), &fake, |_| {}).unwrap();
    assert_eq!(kinds(&lines), ["end"]);
    assert_eq!(lines[0]["timed_out"], true);
    let limited = run(&watch(Until::Any, None), &fake, |_| {
        fake.script("echo 'gh: API rate limit exceeded (HTTP 403)' >&2; exit 1");
    });
    let error = limited.unwrap_err().to_string();
    assert!(error.contains("fewer requests"), "{error}");
}

#[test]
fn a_text_that_acts_on_the_service_needs_its_own_option() {
    let name = super::act::name_actions;
    assert!(name(&[], false).is_ok());
    let error = name(&["/merge".into()], false).unwrap_err().to_string();
    assert!(error.contains("--quick-actions"), "{error}");
    assert!(name(&["/merge".into()], true).is_ok());
}
