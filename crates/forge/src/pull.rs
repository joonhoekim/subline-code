//! Everything about one pull request that its page shows.
use crate::change::{Change, Outcome, Review};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub name: String,
    pub outcome: Outcome,
    /// What the service calls its state, such as "skipped".
    pub word: String,
    pub started: Option<u64>,
    pub ended: Option<u64>,
}

/// One check of the newest commit: a job of the service's own CI, or what
/// another program reported.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Job {
    /// The same as in `Check`. Changes when the job runs again.
    pub id: String,
    pub name: String,
    pub url: String,
    pub outcome: Outcome,
    pub word: String,
    /// The merge waits for it.
    pub required: bool,
    pub started: Option<u64>,
    pub ended: Option<u64>,
    pub steps: Vec<Step>,
    /// Steps that were left out.
    pub more_steps: u64,
    /// How to reach it on the service. None for a check of another program,
    /// which has no log there and cannot be started again from here.
    pub handle: Option<Handle>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Handle {
    /// The repository it runs in. A fork runs its own pipelines on GitLab.
    pub repo: String,
    pub job: u64,
    /// The run or pipeline with the other jobs that started together.
    pub run: Option<u64>,
}

impl Job {
    /// Seconds it took, or has taken by `now`.
    pub fn took(&self, now: u64) -> Option<u64> {
        took(self.started, self.ended, self.outcome, now)
    }

    /// The log is complete once the job ended. GitHub has none before.
    pub fn has_log(&self) -> bool {
        self.handle.is_some() && self.outcome != Outcome::Pending && self.word != "skipped"
    }

    pub fn reruns(&self) -> bool {
        self.handle.is_some() && self.outcome == Outcome::Failed
    }
}

impl Step {
    pub fn took(&self, now: u64) -> Option<u64> {
        took(self.started, self.ended, self.outcome, now)
    }
}

fn took(started: Option<u64>, ended: Option<u64>, outcome: Outcome, now: u64) -> Option<u64> {
    let end = match ended {
        Some(end) => end,
        None if outcome == Outcome::Pending => now,
        None => return None,
    };
    end.checked_sub(started?)
}

/// `1h 4m`, `3m 20s` or `8s`.
pub fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// Something a person or a program wrote.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Remark {
    pub id: String,
    pub author: String,
    pub body: String,
    pub url: String,
    pub at: u64,
    pub verdict: Option<Review>,
}

/// A discussion about lines of a file, or about the whole on GitLab.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Thread {
    pub id: String,
    pub path: Option<String>,
    /// The last line it is about, as the file is or was.
    pub line: Option<u64>,
    /// Those lines and what is above them, with the marks of a diff.
    pub code: Vec<String>,
    pub resolved: bool,
    pub resolved_by: Option<String>,
    /// The code has changed since.
    pub outdated: bool,
    pub can_reply: bool,
    pub can_resolve: bool,
    pub remarks: Vec<Remark>,
    /// Older replies that were left out.
    pub hidden: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Merge,
    Squash,
    Rebase,
}

impl Method {
    pub fn word(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Merge, Self::Squash, Self::Rebase]
            .into_iter()
            .find(|m| m.word() == text)
    }
}

/// What the service does with the branch after the merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
    /// It stays, and a merge cannot say otherwise.
    #[default]
    Stays,
    /// The repository deletes branches that were merged.
    Deleted,
    /// Each merge says. The value is what the repository or the author chose.
    Choice(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// The service would merge it now.
    Open,
    /// Something in `Merge::needs` is missing.
    Shut,
    /// The service is still working it out.
    #[default]
    Unknown,
}

/// What a merge needs and does.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Merge {
    pub gate: Gate,
    /// What the service still requires, in words.
    pub needs: Vec<String>,
    /// Those the repository allows, the usual one first. Empty when the user
    /// may not merge.
    pub methods: Vec<Method>,
    pub branch: Fate,
    /// The service can merge by itself once nothing is missing.
    pub auto: bool,
    /// It is going to.
    pub waiting: bool,
    /// Merges go through a queue.
    pub queue: bool,
    /// It is in that queue. One that only waits for its checks is not yet.
    pub queued: bool,
}

/// What the user may do with it besides merging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Rights {
    pub comment: bool,
    /// Run failed jobs again.
    pub rerun: bool,
    pub ready: bool,
    pub close: bool,
    pub reopen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pull {
    pub change: Change,
    /// The user's own name on the service.
    pub viewer: String,
    /// What the service calls it in requests that change it.
    pub node: String,
    pub body: String,
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub files: Option<u64>,
    pub jobs: Vec<Job>,
    /// Jobs, threads and comments that were left out.
    pub more_jobs: u64,
    pub more_threads: bool,
    pub more_remarks: bool,
    pub threads: Vec<Thread>,
    /// Comments and reviews, the oldest first.
    pub remarks: Vec<Remark>,
    pub merge: Merge,
    pub rights: Rights,
}

impl Pull {
    /// Failed and waiting jobs first, in the order of the service otherwise.
    pub(crate) fn sort_jobs(&mut self) {
        self.jobs.sort_by_key(|job| match job.outcome {
            Outcome::Failed => 0,
            Outcome::Pending => 1,
            Outcome::Passed => 2,
        });
    }

    /// The job a person means by its number, its name or the end of it.
    pub fn job(&self, text: &str) -> Result<&Job, String> {
        let number =
            |j: &&Job| j.id == text || j.handle.as_ref().is_some_and(|h| h.job.to_string() == text);
        if let Some(job) = self.jobs.iter().find(number) {
            return Ok(job);
        }
        let exact: Vec<_> = self.jobs.iter().filter(|j| j.name == text).collect();
        let low = text.to_lowercase();
        let part = |j: &&Job| j.name.to_lowercase().contains(&low);
        let found = if exact.is_empty() {
            self.jobs.iter().filter(part).collect()
        } else {
            exact
        };
        match found[..] {
            [job] => Ok(job),
            [] => Err(format!("No check is called {text}")),
            _ => {
                let names: Vec<_> = found
                    .iter()
                    .map(|j| format!("{} ({})", j.name, j.id))
                    .collect();
                Err(format!("Several checks match: {}", names.join(", ")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_counted_only_where_it_is_known() {
        let mut step = Step {
            name: "build".into(),
            outcome: Outcome::Pending,
            word: "running".into(),
            started: Some(100),
            ended: None,
        };
        assert_eq!(step.took(160), Some(60));
        step.outcome = Outcome::Failed;
        assert_eq!(step.took(160), None);
        step.ended = Some(90);
        assert_eq!(step.took(160), None);
        assert_eq!(duration(8), "8s");
        assert_eq!(duration(200), "3m 20s");
        assert_eq!(duration(3840), "1h 4m");
    }
}
