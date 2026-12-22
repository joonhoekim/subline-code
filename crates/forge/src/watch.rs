//! What happened to a pull request since the last look. The caller keeps a
//! cursor, which holds all that is needed to tell. No file or server
//! remembers anything, so several watchers do not disturb each other.
use crate::{
    Change,
    change::{Outcome, Review, State},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// A comment, a comment on a line or a review.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Post {
    pub id: String,
    pub author: String,
    /// Written by the account that reads.
    pub own: bool,
    pub body: String,
    pub url: String,
    /// When others could first see it.
    pub at: u64,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub verdict: Option<Review>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub change: Change,
    /// The oldest first.
    pub posts: Vec<Post>,
    /// Older comments than these exist that could not be read.
    pub incomplete: bool,
}

/// A service can show a comment later than one that was written after it.
/// Comments from this long before the newest one are told apart by name.
const OVERLAP: u64 = 600;

/// The first look has to read comments from this long ago, unless it starts at
/// the beginning.
pub const LOOK_BACK: u64 = 3600;

/// Workflows can start further checks just after the last one ended.
const SETTLE: u64 = 20;

/// A commit gets its first check within this time, or it has none.
const FIRST_CHECK: u64 = 120;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cursor {
    /// The address of the pull request, so that a cursor is not used on
    /// another one.
    of: String,
    /// The time of the newest comment that was reported.
    seen: u64,
    ids: Vec<u32>,
    head: String,
    failed: Vec<u32>,
    finished: Option<Verdict>,
    review: Review,
    conflict: bool,
    state: State,
}

/// How the checks of one commit ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Passed,
    Failed,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Report the present state, and comments from now on.
    Present,
    /// Report only what changes from now on.
    Now,
    /// Report the present state and every comment.
    Beginning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Checks,
    Review,
    Merged,
    Any,
}

impl Until {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "checks" => Self::Checks,
            "review" => Self::Review,
            "merged" => Self::Merged,
            "any" => Self::Any,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Comment(Post),
    /// A review that approves or asks for changes.
    Reviewed(Post),
    /// What all reviews amount to.
    Decision(Review),
    Conflict(bool),
    CheckFailed {
        name: String,
        url: String,
    },
    ChecksFinished {
        verdict: Verdict,
        total: u32,
        failing: Vec<String>,
    },
    State(State),
}

/// FNV-1a. The names only have to differ within one pull request.
fn short(id: &str) -> u32 {
    id.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

impl Cursor {
    pub fn start(start: Start, snapshot: &Snapshot, now: u64) -> Self {
        let change = &snapshot.change;
        let blank = Self {
            of: change.url.clone(),
            seen: 0,
            ids: vec![],
            head: change.head.clone(),
            failed: vec![],
            finished: None,
            review: Review::None,
            conflict: false,
            state: State::Open,
        };
        // Without a recent comment the next look would reach back to the
        // first one and take all of them for new.
        let current = || {
            let mut cursor = step(&blank, snapshot, now).1;
            cursor.seen = cursor.seen.max(now.saturating_sub(LOOK_BACK / 2));
            cursor
        };
        match start {
            Start::Beginning => blank,
            Start::Now => current(),
            Start::Present => {
                let current = current();
                Self {
                    seen: current.seen,
                    ids: current.ids,
                    ..blank
                }
            }
        }
    }

    /// How far back the next look has to read.
    pub fn since(&self) -> u64 {
        self.seen.saturating_sub(OVERLAP)
    }

    pub fn encode(&self) -> String {
        let text = serde_json::to_string(self).expect("plain data");
        format!("1.{}", URL_SAFE_NO_PAD.encode(text))
    }

    pub fn decode(text: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(text.strip_prefix("1.")?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn belongs_to(&self, change: &Change) -> bool {
        self.of == change.url
    }
}

/// The events between `cursor` and `snapshot`, and the cursor after them.
pub fn step(cursor: &Cursor, snapshot: &Snapshot, now: u64) -> (Vec<Event>, Cursor) {
    let mut next = cursor.clone();
    let mut events = vec![];
    let recent = |at: u64, seen: u64| at + OVERLAP >= seen;
    for post in &snapshot.posts {
        if !recent(post.at, cursor.seen) || cursor.ids.contains(&short(&post.id)) {
            continue;
        }
        next.seen = next.seen.max(post.at);
        next.ids.push(short(&post.id));
        events.push(if post.verdict.is_some() {
            Event::Reviewed(post.clone())
        } else {
            Event::Comment(post.clone())
        });
    }
    // Forget the names that are too old to be confused with anything new.
    // One that is still listed stays until it falls out of the overlap.
    let old: Vec<u32> = snapshot
        .posts
        .iter()
        .filter(|p| !recent(p.at, next.seen))
        .map(|p| short(&p.id))
        .collect();
    next.ids.retain(|id| !old.contains(id));

    let change = &snapshot.change;
    if change.review != cursor.review {
        next.review = change.review;
        // Many repositories want a review of everything. That nobody has
        // reviewed yet is not news, but a decision that was taken back is.
        let decided = |r: Review| !matches!(r, Review::None | Review::Required);
        if decided(change.review) || decided(cursor.review) {
            events.push(Event::Decision(change.review));
        }
    }
    if let Some(conflict) = change.conflict
        && conflict != cursor.conflict
        && change.state.is_open()
    {
        next.conflict = conflict;
        events.push(Event::Conflict(conflict));
    }
    if change.head != cursor.head {
        next.head = change.head.clone();
        next.failed.clear();
        next.finished = None;
    }
    let checks = &change.checks;
    for check in &checks.failing {
        let id = short(&check.id);
        if !next.failed.contains(&id) {
            next.failed.push(id);
            events.push(Event::CheckFailed {
                name: check.name.clone(),
                url: check.url.clone(),
            });
        }
    }
    let verdict = match checks.outcome {
        _ if checks.pending > 0 => None,
        None => (now >= change.updated + FIRST_CHECK).then_some(Verdict::None),
        Some(Outcome::Pending) => None,
        Some(Outcome::Failed) => Some(Verdict::Failed),
        Some(Outcome::Passed) => {
            let settled = checks.ended.is_none_or(|t| now >= t + SETTLE);
            settled.then_some(Verdict::Passed)
        }
    };
    if checks.pending > 0 {
        // Something runs again, and its end is news.
        next.finished = None;
    } else if verdict.is_some() && verdict != next.finished {
        next.finished = verdict;
        events.push(Event::ChecksFinished {
            verdict: verdict.expect("checked above"),
            total: checks.total,
            failing: checks.failing.iter().map(|c| c.name.clone()).collect(),
        });
    }
    if change.state != cursor.state {
        next.state = change.state;
        // A draft that becomes ready asks nobody to act.
        if change.state.is_open() != cursor.state.is_open() || !change.state.is_open() {
            events.push(Event::State(change.state));
        }
    }
    (events, next)
}

impl Event {
    /// Whether a wait for `until` ends here. A conflict stops the checks of a
    /// pull request from starting, and a closed one gets no more of anything.
    pub fn ends(&self, until: Until) -> bool {
        match self {
            Self::State(state) if !state.is_open() => true,
            Self::CheckFailed { .. } | Self::ChecksFinished { .. } => {
                matches!(until, Until::Checks | Until::Any)
            }
            Self::Conflict(true) => matches!(until, Until::Checks | Until::Any),
            Self::Comment(_) | Self::Reviewed(_) | Self::Decision(_) => {
                matches!(until, Until::Review | Until::Any)
            }
            Self::State(_) | Self::Conflict(false) => until == Until::Any,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Comment(_) => "comment",
            Self::Reviewed(_) => "review",
            Self::Decision(_) => "review_decision",
            Self::Conflict(true) => "conflict",
            Self::Conflict(false) => "conflict_resolved",
            Self::CheckFailed { .. } => "check_failed",
            Self::ChecksFinished { .. } => "checks_finished",
            Self::State(State::Merged) => "merged",
            Self::State(State::Closed) => "closed",
            Self::State(_) => "reopened",
        }
    }

    pub fn json(&self) -> serde_json::Value {
        let mut value = json!({"event": self.kind()});
        let more = match self {
            Self::Comment(post) | Self::Reviewed(post) => json!({
                "author": post.author,
                "own": post.own,
                "verdict": post.verdict,
                "path": post.path,
                "line": post.line,
                "url": post.url,
                "at": post.at,
                "untrusted_text": post.body,
            }),
            Self::Decision(review) => json!({"decision": review}),
            Self::CheckFailed { name, url } => json!({"name": name, "url": url}),
            Self::ChecksFinished {
                verdict,
                total,
                failing,
            } => json!({"result": verdict, "total": total, "failing": failing}),
            Self::Conflict(_) | Self::State(_) => json!({}),
        };
        let fields = value.as_object_mut().expect("an object");
        fields.extend(more.as_object().expect("an object").clone());
        value
    }

    /// Lines for a person or an agent. Text from outside is behind a bar.
    pub fn text(&self) -> String {
        match self {
            Self::Comment(post) | Self::Reviewed(post) => {
                let mut head = format!("{}  @{}", self.kind(), post.author);
                if post.own {
                    head += " (this account)";
                }
                if let Some(verdict) = post.verdict {
                    head += &format!("  {}", verdict.word());
                }
                if let Some(path) = &post.path {
                    head += &format!("  {path}");
                    if let Some(line) = post.line {
                        head += &format!(":{line}");
                    }
                }
                head += &format!("  {}", post.url);
                for line in post.body.lines() {
                    head += &format!("\n  | {line}");
                }
                head
            }
            Self::Decision(review) => format!("{}  {}", self.kind(), review.word()),
            Self::CheckFailed { name, url } => format!("check_failed  {name}  {url}"),
            Self::ChecksFinished {
                verdict,
                total,
                failing,
            } => match verdict {
                Verdict::Passed => format!("checks_finished  all {total} passed"),
                Verdict::None => "checks_finished  this commit has no checks".into(),
                Verdict::Failed => format!("checks_finished  failing: {}", failing.join(", ")),
            },
            Self::Conflict(_) | Self::State(_) => self.kind().into(),
        }
    }
}

#[cfg(test)]
mod tests;
