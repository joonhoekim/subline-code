//! A pull request as the workbench shows it.
use crate::issue::Which;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Draft,
    Open,
    Merged,
    Closed,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    pub fn is_open(self) -> bool {
        matches!(self, Self::Draft | Self::Open)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    /// Nobody has to review it, or nobody has yet.
    #[default]
    None,
    Required,
    Approved,
    ChangesRequested,
}

impl Review {
    pub fn word(self) -> &'static str {
        match self {
            Self::None => "no review",
            Self::Required => "review required",
            Self::Approved => "approved",
            Self::ChangesRequested => "changes requested",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    Passed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Changes when the check runs again.
    pub id: String,
    pub name: String,
    pub url: String,
}

/// The checks of the newest commit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Checks {
    /// None when the commit has no checks.
    pub outcome: Option<Outcome>,
    pub total: u32,
    pub pending: u32,
    pub failing: Vec<Check>,
    /// When the last one ended.
    pub ended: Option<u64>,
}

impl Checks {
    pub fn describe(&self) -> String {
        match self.outcome {
            None => "no checks".into(),
            Some(Outcome::Passed) => format!("{} checks passed", self.total),
            Some(Outcome::Pending) => format!("{} of {} checks pending", self.pending, self.total),
            Some(Outcome::Failed) if self.pending > 0 => {
                format!("{} failing, {} pending", self.failing.len(), self.pending)
            }
            Some(Outcome::Failed) => {
                format!("{} of {} checks failing", self.failing.len(), self.total)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// The repository it wants to change.
    pub repo: String,
    pub author: String,
    pub state: State,
    /// The branch with the commits, and the repository that has it. A deleted
    /// fork leaves None.
    pub branch: String,
    pub source: Option<String>,
    pub base: String,
    /// The newest commit.
    pub head: String,
    pub checks: Checks,
    pub review: Review,
    pub unresolved: u32,
    /// None while the service is still working it out.
    pub conflict: Option<bool>,
    /// Whether people with access to `repo` may push to the branch.
    pub editable: bool,
    pub updated: u64,
}

impl Change {
    /// One line about everything that is not the title.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.state.word().to_owned()];
        if self.state.is_open() {
            if self.conflict == Some(true) {
                parts.push("conflict".into());
            }
            parts.push(self.checks.describe());
            if self.review != Review::None {
                parts.push(self.review.word().into());
            }
            if self.unresolved > 0 {
                parts.push(format!("{} unresolved", self.unresolved));
            }
        }
        parts.join(" · ")
    }
}

/// Whose pull requests to list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    #[default]
    Any,
    /// The user wrote them.
    Author,
    /// The user is asked for a review.
    Reviewer,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Query {
    pub which: Which,
    pub role: Role,
    pub words: String,
    pub limit: u32,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            which: Which::Open,
            role: Role::Any,
            words: String::new(),
            limit: 30,
        }
    }
}

#[cfg(test)]
pub(crate) fn example() -> Change {
    Change {
        number: 7,
        title: "Fix the crash".into(),
        url: "https://github.com/o/r/pull/7".into(),
        repo: "o/r".into(),
        author: "ann".into(),
        state: State::Open,
        branch: "fix".into(),
        source: Some("o/r".into()),
        base: "main".into(),
        head: "a".repeat(40),
        checks: Checks::default(),
        review: Review::None,
        unresolved: 0,
        conflict: Some(false),
        editable: true,
        updated: 1000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_says_what_stands_in_the_way() {
        let mut change = example();
        assert_eq!(change.summary(), "open · no checks");
        change.conflict = Some(true);
        change.review = Review::ChangesRequested;
        change.unresolved = 2;
        change.checks = Checks {
            outcome: Some(Outcome::Pending),
            total: 5,
            pending: 3,
            ..Checks::default()
        };
        assert_eq!(
            change.summary(),
            "open · conflict · 3 of 5 checks pending · changes requested · 2 unresolved"
        );
        change.state = State::Merged;
        assert_eq!(change.summary(), "merged");
    }
}
