//! What waits for the user: questions a lead put with `slc ask`, and requests
//! an agent's hook holds until somebody answers. Both show on the same card,
//! which opens only when the user asks for it.
pub mod body;
pub mod card;
mod nudge;
pub mod questions;
pub mod requests;
mod state;

pub use nudge::nudge;
pub use questions::{Question, Questions};
pub use requests::Request;
pub use state::{Board, QuestionJob};
use std::path::Path;
use subline_terminal_proto::Decision;

/// Something that waits, as last read.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Question(Question),
    Request(Request),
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

/// The answer to one part.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Options(Vec<usize>),
    Words(String),
}

/// What the user decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The answers to each part.
    Answers(Vec<Reply>),
    /// No, with a reason that may be empty.
    Refuse(String),
}

impl Reply {
    fn words(self, options: &[String]) -> Vec<String> {
        match self {
            Self::Options(picked) => {
                let label = |i: usize| options.get(i).cloned();
                picked.into_iter().filter_map(label).collect()
            }
            Self::Words(text) => vec![text],
        }
    }
}

impl Item {
    /// Whether both are the same one, also after something about it changed.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Question(a), Self::Question(b)) => a.is(b.id, b.asked_ms),
            (Self::Request(a), Self::Request(b)) => requests::same(&a.pending, &b.pending),
            _ => false,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::Question(q) => format!("Question D{} from {}", q.id, self.asker()),
            Self::Request(r) => {
                let asked = &r.pending.asked;
                let agent = body::visible(&asked.agent);
                let what = match asked.questions.is_empty() {
                    true => format!("asks to use {}", body::visible(&asked.tool)),
                    false => "has a question".into(),
                };
                // A session often has the name of its agent.
                match self.asker() {
                    asker if asker == agent => format!("{agent} {what}"),
                    asker => format!("{agent} {what} in {asker}"),
                }
            }
        }
    }

    /// The button that says no.
    pub fn refusal(&self) -> &'static str {
        match self {
            Self::Question(_) => "Decline",
            Self::Request(_) => "Deny",
        }
    }

    /// In a line: what is asked.
    pub fn summary(&self) -> String {
        match self {
            Self::Question(q) => body::visible(&q.text.replace('\n', " ")),
            Self::Request(r) => requests::summary(&r.pending.asked),
        }
    }

    /// Who asks.
    pub fn asker(&self) -> String {
        match self {
            Self::Question(q) => match &q.asker {
                Some(asker) => body::visible(&asker.name),
                None => "a command outside a session".into(),
            },
            Self::Request(r) => body::visible(&r.pending.name),
        }
    }

    pub fn root(&self) -> &Path {
        match self {
            Self::Question(q) => &q.root,
            Self::Request(r) => &r.root,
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
            Self::Request(r) => requests::parts(&r.pending.asked),
        }
    }

    /// Bring the verdict to who asked, unless it is no longer asked. It may
    /// wait for another program, so not on the input thread.
    pub fn settle(&self, store: Option<&Questions>, verdict: Verdict) -> Result<(), String> {
        match self {
            Self::Question(q) => {
                let store = store.ok_or("No folder for private files")?;
                let state = match verdict {
                    Verdict::Answers(parts) => {
                        let words = parts.into_iter().flat_map(|p| p.words(&q.options));
                        questions::State::Answered(words.collect::<Vec<_>>().join("\n"))
                    }
                    Verdict::Refuse(why) => questions::State::Declined(why),
                };
                store
                    .end(q.id, q.asked_ms, state)
                    .map_err(|e| format!("{e:#}"))
            }
            Self::Request(r) => {
                let decision: Decision = requests::decision(&r.pending.asked, verdict)?;
                let mut socket = crate::sessions::connect().map_err(|e| e.to_string())?;
                requests::answer(&mut socket, &r.pending, decision)
            }
        }
    }
}
