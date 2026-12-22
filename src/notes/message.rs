//! The plain text that carries notes to an agent. What the user sees before
//! sending is this text, and the command prints the same.
use super::{Note, Side};
use crate::sessions::{clean, reorders};

/// Lines of code quoted for one note. The place names the rest.
const QUOTED: usize = 20;

/// What a terminal does not show as it is. The user would send something else
/// than the text on screen.
fn hidden(c: char) -> bool {
    c.is_control() && c != '\t' || reorders(c)
}

pub fn message<'a>(notes: impl IntoIterator<Item = &'a Note>) -> String {
    let mut notes: Vec<_> = notes.into_iter().collect();
    notes.sort_by(|a, b| (&a.path, a.line, a.id).cmp(&(&b.path, b.line, b.id)));
    let mut out = match notes.len() {
        1 => "Review note on the code in this worktree:\n".to_owned(),
        n => format!("{n} review notes on the code in this worktree:\n"),
    };
    for (i, note) in notes.iter().enumerate() {
        let number = if notes.len() > 1 {
            format!("{}. ", i + 1)
        } else {
            String::new()
        };
        let path = clean(&note.path.to_string_lossy());
        let hint = match (note.side, note.outdated) {
            (Side::Old, _) => "  (removed code, numbered as before the change)",
            (_, true) => "  (this code has changed since the note was written)",
            _ => "",
        };
        out.push_str(&format!("\n{number}{path}:{}{hint}\n", note.lines()));
        for line in note.code.iter().take(QUOTED) {
            let line = line.replace(hidden, "�");
            out.push_str(format!("> {line}").trim_end());
            out.push('\n');
        }
        if note.code.len() > QUOTED {
            out.push_str(&format!("> … {} more lines\n", note.code.len() - QUOTED));
        }
        for line in note.text.trim_end().lines() {
            out.push_str(&line.replace(hidden, ""));
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Place;

    pub fn note(id: u64, path: &str, line: u32, code: &[&str], text: &str) -> Note {
        let place = Place::new(path.into(), Side::New, line, code, 0..code.len());
        Note {
            id,
            path: place.path,
            side: place.side,
            line,
            code: place.code,
            above: vec![],
            below: vec![],
            text: text.into(),
            created: 0,
            sent: None,
            resolved: false,
            outdated: false,
            repeated: false,
        }
    }

    #[test]
    fn a_message_names_the_place_quotes_the_code_and_cannot_leave_a_paste() {
        let one = note(
            1,
            "src/b.rs",
            7,
            &["\tlet a = 1;\u{202e}", ""],
            "Name it.\n\nSee \x1b[201~\u{2066}docs",
        );
        assert_eq!(
            message([&one]),
            "Review note on the code in this worktree:\n\nsrc/b.rs:7-8\n> \tlet a = 1;�\n>\nName it.\n\nSee [201~docs"
        );
        let mut two = note(2, "src/a.rs", 9, &["x"; 30], "Too long");
        two.outdated = true;
        let mut three = note(3, "src/b.rs", 2, &["gone"], "Why?");
        three.side = Side::Old;
        let text = message([&one, &two, &three]);
        assert!(text.starts_with("3 review notes"));
        assert!(text.contains("\n1. src/a.rs:9-38  (this code has changed"));
        assert!(text.contains("\n> … 10 more lines\nToo long\n\n2. src/b.rs:2  (removed code"));
        assert!(text.contains("\n3. src/b.rs:7-8\n"));
    }
}
