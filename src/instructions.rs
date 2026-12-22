//! What the buttons that hand something to an agent say: one instruction for
//! each kind of work. slc puts the facts of the moment below it. The user can
//! change every instruction and choose its agent, for a project or for all.
pub mod comments;
pub mod draft;
pub mod facts;
mod given;
pub mod page;

use crate::project_settings::Settings;

/// Where the settings and the approvals keep them.
pub const TABLE: &str = "instructions";
/// In bytes. The facts come on top.
pub const LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    CommitMessage,
    PullRequest,
    Commit,
    Git,
    Conflicts,
    Checks,
    Comments,
    Issue,
}

impl Work {
    pub const ALL: [Self; 8] = [
        Self::CommitMessage,
        Self::PullRequest,
        Self::Commit,
        Self::Git,
        Self::Conflicts,
        Self::Checks,
        Self::Comments,
        Self::Issue,
    ];

    /// The name in a file of settings.
    pub fn id(self) -> &'static str {
        match self {
            Self::CommitMessage => "commit-message",
            Self::PullRequest => "pull-request",
            Self::Commit => "failed-commit",
            Self::Git => "failed-git",
            Self::Conflicts => "conflicts",
            Self::Checks => "failed-checks",
            Self::Comments => "review-comments",
            Self::Issue => "issue",
        }
    }

    pub fn find(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::CommitMessage => "Draft a commit message",
            Self::PullRequest => "Draft a pull request",
            Self::Commit => "Failed commit",
            Self::Git => "Failed push or other Git command",
            Self::Conflicts => "Conflicts",
            Self::Checks => "Failed checks",
            Self::Comments => "Review comments",
            Self::Issue => "Issue",
        }
    }

    /// A text for a field. The others are work in a session.
    pub fn drafts(self) -> bool {
        matches!(self, Self::CommitMessage | Self::PullRequest)
    }

    pub fn built_in(self) -> &'static str {
        match self {
            Self::CommitMessage => {
                "Write the message for the commit described below. The first line is a \
                summary of at most 72 characters. Follow the style of the recent commits. \
                Where the reason is not obvious from the summary, add an empty line and a \
                short text about what changed and why. Do not invent reasons. Answer with \
                the message alone, without quotes or a code block."
            }
            Self::PullRequest => {
                "Write the title and the description of a pull request for the commits \
                below. The first line of the answer is the title, at most 72 characters. An \
                empty line and the description in Markdown follow. Say what changes for the \
                people who use or maintain it and how it was checked, as far as the commits \
                say so. Keep the headings of the description so far. Answer with that text \
                alone, without a code block around it."
            }
            Self::Commit => {
                "A commit in this checkout was refused. Find out why from the output below \
                and correct the cause. Do not skip or weaken a hook, and leave unrelated \
                changes alone. Do not commit. Say what you changed, so that I can commit \
                again."
            }
            Self::Git => {
                "A Git command in this checkout failed. Find out why from the output below \
                and correct what can be corrected in the files. Do not push, do not force \
                anything, do not discard commits or changes, and do not skip a hook. When \
                the cause is not in this checkout, such as missing rights or a rule of the \
                server, explain what I have to do."
            }
            Self::Conflicts => {
                "Resolve the conflicts listed below. First check that no other Git command \
                runs here. Read both sides and the commits they come from, and keep what \
                each of them meant to do. Take no side as a whole unless the other one has \
                nothing to keep. Do not abort or reset, do not discard changes and do not \
                push. Run the tests for what you touched, stage the resolved files, and \
                stop before you continue the operation. Say what you decided for each file."
            }
            Self::Checks => {
                "Checks of a pull request failed. Find the cause of each from the names and \
                logs below, reproduce it here where that is possible, and correct it in this \
                checkout. Do not weaken or skip a test or a check. Do not commit or push. \
                Say which failures have a cause outside of this branch."
            }
            Self::Comments => {
                "Reviewers left the comments below on the pull request of this checkout. \
                Look at the code each one is about. Make one coherent change for those that \
                are right. Where you disagree or the comment is a question, change nothing \
                and give me an answer that I can post. Do not commit, push or reply on the \
                service."
            }
            Self::Issue => {
                "Work on the issue named below in this checkout. Read it first. Look for the \
                cause in the code before you change anything, keep the change to what the \
                issue needs, and add a test where the project has tests. Do not commit or \
                push. Say what you did and what is still open."
            }
        }
    }
}

/// What a file of settings says about one kind of work.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Instruction {
    pub agent: Option<String>,
    pub text: Option<String>,
}

/// What applies in a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub agent: Option<String>,
    pub text: String,
    /// The repository suggests another text, which the user has not read yet.
    pub waits: bool,
}

pub fn chosen(settings: &Settings, work: Work) -> Chosen {
    let own = settings.instruction(work.id());
    let text = own.text.unwrap_or_else(|| work.built_in().to_owned());
    Chosen {
        agent: own.agent,
        text,
        waits: settings.unapproved(&key(work.id())).is_some(),
    }
}

/// The name under which a text from the repository is approved.
pub fn key(id: &str) -> String {
    format!("{TABLE}.{id}")
}

/// Whether a person who reads the text sees all of it as it is.
pub fn check(text: &str) -> Result<(), String> {
    let odd =
        |c: char| c.is_control() && !matches!(c, '\n' | '\t') || crate::project_settings::hidden(c);
    if text.len() > LIMIT {
        Err("Use an instruction of up to 16 KB".into())
    } else if text.trim().is_empty() {
        Err("The instruction is empty".into())
    } else if text.chars().any(odd) {
        Err("The instruction has characters that do not show".into())
    } else {
        Ok(())
    }
}
