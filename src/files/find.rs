//! What a file lends to a search in the page.
use super::{Preview, place};
use crate::find::{Hit, Text};
use std::sync::Arc;

impl Text for Preview {
    fn lines(&self) -> Arc<Vec<String>> {
        match self.reading() {
            Some(document) => document.strings.clone(),
            // Positions in the source mean nothing in the document to come.
            None if self.is_reading() => Arc::default(),
            None => self.lines.clone(),
        }
    }

    fn version(&self) -> u64 {
        self.reading().map_or(self.version, |d| d.version)
    }

    fn load_all(&self) {
        Preview::load_all(self);
    }

    fn loading(&self) -> bool {
        self.waiting() || self.unread().is_some()
    }

    fn limit(&self) -> Option<String> {
        self.truncated.then(|| place::size(self.limit))
    }

    fn top(&self) -> usize {
        if self.is_reading() {
            self.text_on_top()
        } else {
            Preview::top(self)
        }
    }

    fn reveal(&self, hit: Hit) {
        if self.is_reading() {
            self.reveal_text(hit.line, hit.start);
        } else {
            Preview::reveal(self, hit.line, hit.start);
        }
    }
}
