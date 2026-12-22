//! Issues and what to list.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created: u64,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub open: bool,
    pub author: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub updated: u64,
    /// Empty in a list.
    pub body: String,
    /// Empty in a list.
    pub comments: Vec<Comment>,
    /// Older comments that were left out.
    pub more_comments: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Which {
    #[default]
    Open,
    Closed,
    All,
}

impl Which {
    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Query {
    pub which: Which,
    pub mine: bool,
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub words: String,
    pub limit: u32,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            which: Which::Open,
            mine: false,
            author: None,
            assignee: None,
            labels: vec![],
            words: String::new(),
            limit: 50,
        }
    }
}

/// Split at spaces outside double quotes.
fn words(text: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => found.push(String::new()),
            c => found.last_mut().expect("never empty").push(c),
        }
    }
    found.retain(|w| !w.is_empty());
    found
}

impl Query {
    /// Read what a person types in a search: words, `label:bug`,
    /// `label:"needs work"`, `author:ann`, `assignee:ann`, `assignee:me`,
    /// `is:closed`. It works the same on both services.
    pub fn search(mut self, text: &str) -> Self {
        self.labels.clear();
        self.author = None;
        self.assignee = None;
        let mut rest = vec![];
        for word in words(text) {
            let Some((name, value)) = word.split_once(':').filter(|(_, v)| !v.is_empty()) else {
                rest.push(word);
                continue;
            };
            let value = value.to_owned();
            match (name, value.as_str()) {
                ("label", _) => self.labels.push(value),
                ("author", _) => self.author = Some(value),
                ("assignee", "me" | "@me") => self.mine = true,
                ("assignee", _) => self.assignee = Some(value),
                ("is" | "state", "open") => self.which = Which::Open,
                ("is" | "state", "closed") => self.which = Which::Closed,
                ("is" | "state", "all") => self.which = Which::All,
                _ => rest.push(word),
            }
        }
        self.words = rest.join(" ");
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_search_separates_filters_from_words() {
        let query = Query::default();
        let query = query.search(r#"crash label:bug label:"needs work" author:ann is:all a:b c:"#);
        assert_eq!(query.labels, ["bug", "needs work"]);
        assert_eq!(query.author.as_deref(), Some("ann"));
        assert_eq!(query.which, Which::All);
        assert_eq!(query.words, "crash a:b c:");
        let query = query.search("assignee:me \"two words\"");
        assert!(query.mine && query.labels.is_empty() && query.author.is_none());
        assert_eq!(query.words, "two words");
    }
}
