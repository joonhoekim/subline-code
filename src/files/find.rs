//! What a file lends to a search in the page.
use super::{Preview, place};
use crate::find::{Hit, Text};
use std::sync::Arc;

impl Text for Preview {
    fn lines(&self) -> Arc<Vec<String>> {
        self.lines.clone()
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn load_all(&self) {
        Preview::load_all(self);
    }

    fn loading(&self) -> bool {
        self.waiting()
    }

    fn limit(&self) -> Option<String> {
        self.truncated.then(|| place::size(self.limit))
    }

    fn top(&self) -> usize {
        Preview::top(self)
    }

    fn reveal(&self, hit: Hit) {
        Preview::reveal(self, hit.line, hit.start);
    }
}
