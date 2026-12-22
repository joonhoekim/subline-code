//! Tell a lead that asked and went on that its answer is there. The user has
//! just answered it, so a fixed line in that session is what they expect. The
//! answer itself is read with the command.
use super::{Question, Questions};
use crate::{
    ports::Process,
    tasks::{now_ms, type_line},
};
use std::cell::Cell;

/// One that waits for the answer reads it within this.
const HEAD_START_MS: u64 = 2_000;
/// Later the conversation has moved on.
const LATEST_MS: u64 = 24 * 3600 * 1000;

pub fn line(id: u64) -> String {
    format!("The user answered D{id}. Run: slc ask wait D{id}")
}

fn due(q: &Question, now: u64, runs: impl Fn(&str) -> Option<bool>) -> bool {
    // First what costs nothing: this looks at every question kept, for as long
    // as a window is open.
    if !q.unread() || q.typed_ms.is_some() {
        return false;
    }
    let since = now.saturating_sub(q.ended_ms.unwrap_or(now));
    let waits = q.waiter.as_deref().is_some_and(|p| runs(p) == Some(true));
    let asker = q.asker.as_ref();
    (HEAD_START_MS..LATEST_MS).contains(&since)
        && !waits
        && asker.is_some_and(|a| a.program.is_some() && runs(&a.process) == Some(true))
}

/// Look once at every answer that nobody has read. Runs away from the input
/// thread. A session that is busy gets its line at a later look.
pub fn nudge(store: &Questions, questions: &[Question]) {
    let now = now_ms();
    for q in questions.iter().filter(|q| due(q, now, Process::runs)) {
        let Some(asker) = &q.asker else { continue };
        let program = asker.program.as_deref().unwrap_or_default();
        let claimed = Cell::new(false);
        let typed = type_line(&asker.place(), program, &line(q.id), || {
            claimed.set(store.claim_line(q.id, q.asked_ms)?);
            Ok(claimed.get())
        });
        // After an error on the way it is unknown whether the line went in.
        if claimed.get() && matches!(typed, Ok(false)) {
            let _ = store.unclaim_line(q.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decisions::questions::{Asker, Draft, State};

    #[test]
    fn a_line_is_due_only_for_an_asker_that_lives_and_does_not_wait() {
        let temp = tempfile::tempdir().unwrap();
        let store = Questions::at(&temp.path().join("state"));
        store
            .ask(Draft {
                text: "q".into(),
                asker: Some(Asker {
                    daemon: vec![],
                    session: 1,
                    process: "lead".into(),
                    name: "lead".into(),
                    program: Some("claude".into()),
                }),
                ..Default::default()
            })
            .unwrap();
        let open = store.read().unwrap().questions.remove(0);
        let lives = |_: &str| Some(true);
        assert!(!due(&open, u64::MAX, lives));
        let answered = Question {
            state: State::Answered("yes".into()),
            ended_ms: Some(1_000),
            ..open
        };
        assert!(!due(&answered, 2_000, lives), "a waiter may still read it");
        assert!(due(&answered, 3_000, lives));
        assert!(!due(&answered, 3_000, |_| Some(false)));
        assert!(!due(&answered, 1_000 + LATEST_MS, lives));
        let waiting = Question {
            waiter: Some("waits".into()),
            ..answered.clone()
        };
        assert!(!due(&waiting, 3_000, lives));
        assert!(due(&waiting, 3_000, |p| Some(p == "lead")));
        let read = Question {
            read_ms: Some(1),
            ..answered
        };
        assert!(!due(&read, 3_000, |_| panic!("no look at a process")));
    }
}
