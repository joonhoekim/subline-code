//! What waits for the user: questions a lead put with `slc ask`. They show as
//! a card that opens only when the user asks for it.
pub mod body;
pub mod card;
mod nudge;
pub mod questions;
mod state;

pub use nudge::nudge;
pub use questions::{Question, Questions};
pub use state::{Board, QuestionJob};
use std::path::Path;

/// Something that waits, as last read.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Question(Question),
}

/// One choice to make on a card.
pub struct Part {
    pub text: Vec<String>,
    /// The label and what it means.
    pub options: Vec<(String, String)>,
    pub recommended: Option<usize>,
    /// Whether more than one option can be taken.
    pub several: bool,
    /// Whether the user can write an answer.
    pub other: bool,
}

/// What the user decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The answers to each part.
    Answers(Vec<Vec<String>>),
    /// No, with a reason that may be empty.
    Refuse(String),
}

impl Item {
    /// Whether both are the same one, also after something about it changed.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Question(a), Self::Question(b)) => a.is(b.id, b.asked_ms),
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::Question(q) => format!("Question D{} from {}", q.id, self.asker()),
        }
    }

    /// The button that says no.
    pub fn refusal(&self) -> &'static str {
        match self {
            Self::Question(_) => "Decline",
        }
    }

    /// In a line: what is asked.
    pub fn summary(&self) -> String {
        match self {
            Self::Question(q) => body::visible(&q.text.replace('\n', " ")),
        }
    }

    /// Who asks.
    pub fn asker(&self) -> String {
        match self {
            Self::Question(q) => match &q.asker {
                Some(asker) => body::visible(&asker.name),
                None => "a command outside a session".into(),
            },
        }
    }

    pub fn root(&self) -> &Path {
        match self {
            Self::Question(q) => &q.root,
        }
    }

    pub fn parts(&self) -> Vec<Part> {
        match self {
            Self::Question(q) => vec![Part {
                text: body::lines(&q.text),
                options: q
                    .options
                    .iter()
                    .map(|o| (o.clone(), String::new()))
                    .collect(),
                recommended: q.recommended,
                several: false,
                other: true,
            }],
        }
    }

    /// Bring the verdict to who asked, unless it is no longer asked. It may
    /// wait for another program, so not on the input thread.
    pub fn settle(&self, store: &Questions, verdict: Verdict) -> Result<(), String> {
        match self {
            Self::Question(q) => {
                let state = match verdict {
                    Verdict::Answers(parts) => {
                        let words: Vec<_> = parts.into_iter().flatten().collect();
                        questions::State::Answered(words.join("\n"))
                    }
                    Verdict::Refuse(why) => questions::State::Declined(why),
                };
                store.end(q.id, q.asked_ms, state)
            }
        }
        .map_err(|e| format!("{e:#}"))
    }
}
