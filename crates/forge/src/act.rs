//! What a person can change on a service. Nothing here asks twice: an answer
//! that does not arrive is looked up, never sent again.
use crate::{
    Client, Kind, Problem, Want,
    change::{Change, Outcome, State},
    clock, github, gitlab,
    problem::Broken,
    pull::{Method, Pull, Remark},
    text,
};
use serde::Serialize;

/// A pull request to create.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Draft {
    pub title: String,
    pub body: String,
    pub base: String,
    /// The branch with the commits and the repository that has it.
    pub branch: String,
    pub source: String,
    pub draft: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Create(Draft),
    Comment {
        body: String,
    },
    Reply {
        thread: String,
        body: String,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
    /// Run one job again.
    Rerun {
        repo: String,
        job: u64,
    },
    /// Run all failed jobs of a run again.
    RerunFailed {
        repo: String,
        run: u64,
    },
    Ready,
    Close,
    Reopen,
    Merge(Order),
    /// Merge once the service finds nothing missing.
    Auto(Order),
    /// Leave the queue, or do not merge by itself any more.
    CancelAuto {
        queue: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Order {
    pub method: Method,
    /// The newest commit the user saw. The service refuses another.
    pub head: String,
    /// Only where the merge decides about it.
    pub delete_branch: Option<bool>,
    /// The repository merges through a queue.
    pub queue: bool,
    /// The branch the user saw it going into. The services do not compare it.
    pub base: String,
}

/// What an act is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subject {
    pub number: u64,
    /// `Pull::node`.
    pub node: String,
    /// The user's own comments from before. One with the same words is not
    /// the one that was just sent.
    pub said: Vec<String>,
}

impl Subject {
    pub fn of(pull: &Pull) -> Self {
        let threads = pull.threads.iter().flat_map(|t| &t.remarks);
        let own = pull.remarks.iter().chain(threads);
        let own = own.filter(|r| r.author == pull.viewer);
        Self {
            number: pull.change.number,
            node: pull.node.clone(),
            said: own.map(|r| r.id.clone()).collect(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Sent {
    /// It happened. A new pull request comes with its number.
    Done(Option<u64>),
    /// The service refused it, or it never left this computer.
    Refused(Problem),
    /// The connection broke after sending.
    Unknown {
        problem: Problem,
        /// The service was asked afterwards and does not show it.
        looked: bool,
    },
}

impl Act {
    /// What it did, for a report.
    pub fn done(&self) -> &'static str {
        match self {
            Self::Create(_) => "Created",
            Self::Comment { .. } => "Comment sent",
            Self::Reply { .. } => "Reply sent",
            Self::Resolve { resolved: true, .. } => "Thread resolved",
            Self::Resolve { .. } => "Thread opened again",
            Self::Rerun { .. } | Self::RerunFailed { .. } => "Running again",
            Self::Ready => "Ready for review",
            Self::Close => "Closed",
            Self::Reopen => "Opened again",
            Self::Merge(order) if order.queue => "Added to the merge queue",
            Self::Merge(_) => "Merged",
            Self::Auto(_) => "The service merges it once nothing is missing",
            Self::CancelAuto { .. } => "It no longer merges by itself",
        }
    }

    /// What is happening, for the time until the answer.
    pub fn doing(&self) -> &'static str {
        match self {
            Self::Create(_) => "Creating the pull request",
            Self::Comment { .. } => "Sending the comment",
            Self::Reply { .. } => "Sending the reply",
            Self::Resolve { resolved: true, .. } => "Resolving the thread",
            Self::Resolve { .. } => "Opening the thread again",
            Self::Rerun { .. } | Self::RerunFailed { .. } => "Starting the checks again",
            Self::Ready => "Marking it as ready",
            Self::Close => "Closing it",
            Self::Reopen => "Opening it again",
            Self::Merge(_) => "Merging",
            Self::Auto(_) => "Turning on the automatic merge",
            Self::CancelAuto { .. } => "Turning off the automatic merge",
        }
    }
}

impl Sent {
    /// What to tell the user about an answer that is not `Done`.
    pub fn message(&self) -> Option<String> {
        match self {
            Self::Done(_) => None,
            Self::Refused(problem) => Some(problem.message()),
            Self::Unknown { looked: true, .. } => Some(
                "The connection broke after sending, and the service does not show it. \
                 It is not sent again by itself. Look once more before you do"
                    .into(),
            ),
            Self::Unknown { .. } => Some(
                "The connection broke after sending. It may have arrived, and the service cannot \
                 be asked now. Look there before you send it again"
                    .into(),
            ),
        }
    }
}

impl Client {
    /// Send `act` once.
    pub fn act(&self, subject: &Subject, act: &Act) -> Sent {
        if let Act::Merge(order) | Act::Auto(order) = act
            && let Err(problem) = self.still(subject.number, order)
        {
            return Sent::Refused(problem);
        }
        let started = clock::now();
        let sent = match self.repo.kind {
            Kind::GitHub => github::write::send(self, subject, act),
            Kind::GitLab => gitlab::write::send(self, subject, act),
        };
        let problem = match sent {
            Ok(number) => return Sent::Done(number),
            Err(Broken::Refused(problem)) => return Sent::Refused(problem),
            Err(Broken::Lost(problem)) => problem,
        };
        // The clocks of the two computers can differ a little.
        match self.arrived(subject, act, started.saturating_sub(120)) {
            Ok(Some(number)) => Sent::Done(number),
            Ok(None) => Sent::Unknown {
                problem,
                looked: true,
            },
            Err(_) => Sent::Unknown {
                problem,
                looked: false,
            },
        }
    }

    /// Whether the pull request still goes into the branch the user saw. The
    /// author can change that at any time, and a merge names only the commit.
    fn still(&self, number: u64, order: &Order) -> Result<(), Problem> {
        let repo = self.repo.path.clone();
        let answers = self.changes(&[Want::Number { repo, number }])?;
        let now = answers.changes.into_iter().flatten().next();
        let now = now.ok_or_else(|| Problem::NotFound(format!("{}#{number}", self.repo.path)))?;
        if now.base == order.base {
            return Ok(());
        }
        Err(Problem::Refused(format!(
            "It goes into {} now, not into {}. Nothing was merged",
            now.base, order.base
        )))
    }

    /// Whether the service shows that `act` happened. The inner value is the
    /// number of a new pull request.
    fn arrived(
        &self,
        subject: &Subject,
        act: &Act,
        since: u64,
    ) -> Result<Option<Option<u64>>, Problem> {
        if let Act::Create(draft) = act {
            let answers = self.changes(&[Want::Branch(draft.branch.clone())])?;
            let title = text::line(&draft.title);
            // GitLab keeps the state of a draft in its title.
            let titled = |t: &str| t == title || t.strip_prefix("Draft: ") == Some(&title);
            let source = |c: &Change| {
                let source = c.source.as_deref().unwrap_or("");
                source.eq_ignore_ascii_case(&draft.source)
            };
            let new = answers.changes.into_iter().flatten().find(|c| {
                c.state.is_open()
                    && titled(&c.title)
                    && source(c)
                    && c.repo.eq_ignore_ascii_case(&self.repo.path)
            });
            return Ok(new.map(|c| Some(c.number)));
        }
        let pull = self.pull(subject.number)?;
        let state = pull.change.state;
        let written = |remarks: &[Remark], body: &str| {
            let body = text::block(body);
            let new = |r: &&Remark| r.at >= since && !subject.said.contains(&r.id);
            let mut new = remarks.iter().filter(new);
            new.any(|r| r.author == pull.viewer && r.body == body)
        };
        let thread = |id: &str| pull.threads.iter().find(|t| t.id == id);
        let handles = || {
            pull.jobs
                .iter()
                .filter_map(|j| Some((j, j.handle.as_ref()?)))
        };
        let yes = match act {
            Act::Create(_) => false,
            Act::Comment { body } => written(&pull.remarks, body),
            Act::Reply { thread: id, body } => {
                thread(id).is_some_and(|t| written(&t.remarks, body))
            }
            Act::Resolve {
                thread: id,
                resolved,
            } => thread(id).is_some_and(|t| t.resolved == *resolved),
            // A job that runs again has another number.
            Act::Rerun { job, .. } => !handles().any(|(_, h)| h.job == *job),
            Act::RerunFailed { run, .. } => {
                handles().any(|(j, h)| h.run == Some(*run) && j.outcome == Outcome::Pending)
            }
            Act::Ready => state == State::Open,
            Act::Close => state == State::Closed,
            Act::Reopen => state.is_open(),
            Act::Merge(order) => state == State::Merged || order.queue && pull.merge.queued,
            Act::Auto(_) => state == State::Merged || pull.merge.waiting,
            Act::CancelAuto { .. } => state.is_open() && !pull.merge.waiting,
        };
        Ok(yes.then_some(None))
    }
}
