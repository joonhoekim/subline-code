//! Tell the user when an automation begins to fail and when it works again.
//! The message has the names and the result, never output.
use super::{runs::News, store::Store};
use crate::notify;
use subline_terminal_proto::Pushed;

/// Call this once a run has ended, whatever its result.
pub fn tell(store: &Store, name: &str, id: u64) {
    let how = match store.news(name, id) {
        Ok(Some(News::Fails(outcome))) => outcome.word(),
        Ok(Some(News::Works)) => "succeeded again",
        _ => return,
    };
    let text = format!("Run {id} {how}. See slc auto runs {name}");
    // It starts the daemon where none runs.
    let sent = notify::push(None, name.to_owned(), text);
    if !matches!(sent, Ok(Pushed::Sent | Pushed::Later)) {
        // The next failure tries again.
        let _ = store.update(name, id, |r| r.told = false);
    }
}
