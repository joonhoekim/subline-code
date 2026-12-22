use super::*;
use crate::change::{Check, Checks, example};

fn post(id: &str, at: u64) -> Post {
    Post {
        id: id.into(),
        author: "ann".into(),
        body: "text".into(),
        at,
        ..Post::default()
    }
}

fn snapshot(posts: &[Post]) -> Snapshot {
    let mut change = example();
    // A pending check keeps the checks out of tests about something else.
    change.checks = running(1);
    Snapshot {
        change,
        posts: posts.to_vec(),
        incomplete: false,
    }
}

fn running(pending: u32) -> Checks {
    Checks {
        outcome: Some(Outcome::Pending),
        total: 3,
        pending,
        ..Checks::default()
    }
}

fn failing(ids: &[&str], pending: u32) -> Checks {
    Checks {
        outcome: Some(Outcome::Failed),
        total: 3,
        pending,
        failing: ids
            .iter()
            .map(|id| Check {
                id: (*id).into(),
                name: format!("job {id}"),
                url: String::new(),
            })
            .collect(),
        ended: Some(5000),
    }
}

fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(Event::kind).collect()
}

fn ids(events: &[Event]) -> Vec<&str> {
    let posts = events.iter().filter_map(|e| match e {
        Event::Comment(p) | Event::Reviewed(p) => Some(p.id.as_str()),
        _ => None,
    });
    posts.collect()
}

#[test]
fn every_comment_is_reported_once_across_saved_cursors() {
    let mut posts = vec![post("a", 1000), post("b", 2000)];
    let mut cursor = Cursor::start(Start::Present, &snapshot(&posts), 0);
    let mut look = |posts: &[Post]| {
        let saved = Cursor::decode(&cursor.encode()).unwrap();
        assert_eq!(saved, cursor);
        let (events, next) = step(&saved, &snapshot(posts), 9000);
        cursor = next;
        ids(&events)
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    assert!(look(&posts).is_empty());
    posts.push(post("d", 3000));
    assert_eq!(look(&posts), ["d"]);
    // Written before "d" but shown after it, and one in the same second.
    posts.push(post("c", 2990));
    posts.push(post("e", 3000));
    assert_eq!(look(&posts), ["c", "e"]);
    assert!(look(&posts).is_empty());
    posts.push(post("f", 90_000));
    assert_eq!(look(&posts), ["f"]);
    assert!(look(&posts).is_empty());
    assert_eq!(cursor.ids.len(), 1, "old names are forgotten");
}

#[test]
fn a_start_decides_how_much_of_the_present_is_news() {
    let mut now = snapshot(&[post("a", 1000)]);
    now.change.review = Review::ChangesRequested;
    now.change.conflict = Some(true);
    now.change.checks = failing(&["1"], 0);
    let events = |start| {
        let cursor = Cursor::start(start, &now, 9000);
        kinds(&step(&cursor, &now, 9000).0)
            .iter()
            .map(|k| k.to_string())
            .collect::<Vec<_>>()
    };
    let state = [
        "review_decision",
        "conflict",
        "check_failed",
        "checks_finished",
    ];
    assert_eq!(events(Start::Present), state);
    assert!(events(Start::Now).is_empty());
    assert_eq!(events(Start::Beginning)[0], "comment");
    assert_eq!(events(Start::Beginning)[1..], state);
}

#[test]
fn a_wait_for_a_review_goes_on_until_somebody_reviews() {
    let mut now = snapshot(&[]);
    now.change.review = Review::Required;
    let cursor = Cursor::start(Start::Present, &now, 0);
    let (events, cursor) = step(&cursor, &now, 9000);
    assert!(events.is_empty(), "{events:?}");
    now.change.review = Review::Approved;
    let (events, cursor) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["review_decision"]);
    assert!(events[0].ends(Until::Review));
    // A new commit can take the approval away.
    now.change.review = Review::Required;
    let (events, _) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["review_decision"]);
}

#[test]
fn a_failure_is_news_at_once_and_again_after_another_attempt() {
    let mut now = snapshot(&[]);
    let cursor = Cursor::start(Start::Present, &now, 0);
    now.change.checks = failing(&["1"], 2);
    let (events, cursor) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["check_failed"]);
    now.change.checks = failing(&["1"], 0);
    let (events, cursor) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["checks_finished"]);
    assert!(step(&cursor, &now, 9000).0.is_empty());
    // The same check fails again after a retry.
    now.change.checks = running(1);
    let (events, cursor) = step(&cursor, &now, 9000);
    assert!(events.is_empty());
    now.change.checks = failing(&["2"], 0);
    let (events, cursor) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["check_failed", "checks_finished"]);
    // A new commit starts over, even when it fails the same way.
    now.change.head = "b".repeat(40);
    now.change.checks = failing(&["3"], 0);
    let (events, _) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["check_failed", "checks_finished"]);
}

#[test]
fn success_waits_for_late_checks_and_a_commit_without_any() {
    let mut now = snapshot(&[]);
    let cursor = Cursor::start(Start::Present, &now, 0);
    now.change.checks = Checks {
        outcome: Some(Outcome::Passed),
        total: 3,
        ended: Some(5000),
        ..Checks::default()
    };
    assert!(step(&cursor, &now, 5010).0.is_empty());
    let (events, next) = step(&cursor, &now, 5020);
    assert_eq!(events[0].text(), "checks_finished  all 3 passed");
    assert!(events[0].ends(Until::Checks) && !events[0].ends(Until::Review));
    assert!(step(&next, &now, 6000).0.is_empty());
    now.change.checks = Checks::default();
    now.change.updated = 5000;
    assert!(step(&cursor, &now, 5100).0.is_empty());
    let (events, _) = step(&cursor, &now, 5120);
    assert!(matches!(
        events[..],
        [Event::ChecksFinished {
            verdict: Verdict::None,
            ..
        }]
    ));
}

#[test]
fn the_end_of_a_pull_request_ends_every_wait() {
    let mut now = snapshot(&[]);
    let cursor = Cursor::start(Start::Present, &now, 0);
    now.change.state = State::Merged;
    now.change.conflict = Some(true);
    let (events, next) = step(&cursor, &now, 9000);
    assert_eq!(kinds(&events), ["merged"]);
    for until in [Until::Checks, Until::Review, Until::Merged, Until::Any] {
        assert!(events[0].ends(until));
    }
    assert!(step(&next, &now, 9000).0.is_empty());
    now.change.state = State::Draft;
    now.change.conflict = None;
    let (events, next) = step(&next, &now, 9000);
    assert_eq!(kinds(&events), ["reopened"]);
    now.change.state = State::Open;
    assert!(step(&next, &now, 9000).0.is_empty());
}

#[test]
fn text_from_outside_stays_behind_a_bar_and_foreign_cursors_are_refused() {
    let mut post = post("a", 1);
    post.body = "first\ncursor 1.fake".into();
    post.path = Some("src/a.rs".into());
    post.line = Some(12);
    post.url = "https://example.org/1".into();
    let event = Event::Comment(post);
    assert_eq!(
        event.text(),
        "comment  @ann  src/a.rs:12  https://example.org/1\n  | first\n  | cursor 1.fake"
    );
    assert_eq!(event.json()["untrusted_text"], "first\ncursor 1.fake");
    for bad in ["", "1.", "1.e30", "2.abc", "now"] {
        assert_eq!(Cursor::decode(bad), None, "{bad}");
    }
    let cursor = Cursor::start(Start::Present, &snapshot(&[]), 0);
    let mut other = example();
    other.url += "1";
    assert!(!cursor.belongs_to(&other));
}
