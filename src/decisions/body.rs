//! The text of a question or a request as a person reads it. Nothing of it may be hidden, as
//! what is not seen cannot be judged.
use serde_json::Value;
use subline_terminal_proto::{
    Permission,
    paths::{ending, homely},
};

/// The most characters of a folder's path: a few rows of a small card.
const LONGEST_FOLDER: usize = 120;

/// Whether a terminal acts on it, hides it, or shows it as an empty cell.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || crate::sessions::reorders(c)
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// The text with everything written out that would not show. A tab stays one,
/// and the drawing gives it a mark.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\t' && hidden(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Every line of a text. A carriage return is no line break here, and shows.
pub fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(visible).collect()
}

fn field(name: &str, value: &Value, out: &mut Vec<String>) {
    let mark = match name {
        "old_string" => "- ",
        "new_string" => "+ ",
        _ => "  ",
    };
    let text = match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    };
    // A value never starts at the edge, so it cannot pass for another field.
    let name = visible(name);
    if text.contains('\n') || mark != "  " {
        out.push(format!("{name}:"));
        out.extend(lines(&text).iter().map(|line| format!("{mark}{line}")));
    } else {
        out.push(format!("{name}: {}", visible(&text)));
    }
}

/// The folder a tool is to run in, when its agent told one.
fn folder(asked: &Permission) -> Option<String> {
    let home = std::env::home_dir();
    let path = homely(asked.cwd.as_ref()?, home.as_deref());
    Some(format!("in {}", visible(&ending(&path, LONGEST_FOLDER))))
}

/// The folder and all of the input of a tool, what it runs or changes first.
pub fn request(asked: &Permission) -> Vec<String> {
    let mut out = Vec::from_iter(folder(asked));
    let Ok(Value::Object(fields)) = serde_json::from_str(&asked.input) else {
        out.extend(lines(&asked.input));
        return out;
    };
    const FIRST: [&str; 4] = ["command", "file_path", "old_string", "new_string"];
    for name in FIRST {
        if let Some(value) = fields.get(name) {
            field(name, value, &mut out);
        }
    }
    for (name, value) in fields.iter().filter(|(n, _)| !FIRST.contains(&n.as_str())) {
        field(name, value, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use subline_terminal_proto::SessionId;

    fn asked(tool: &str, input: &str) -> Permission {
        Permission {
            session: SessionId(3),
            agent: "claude".into(),
            tool: tool.into(),
            input: input.into(),
            always: vec![],
            questions: vec![],
            cwd: None,
        }
    }

    #[test]
    fn the_folder_comes_first_with_its_end_and_nothing_hidden() {
        let told = |cwd: String| {
            let cwd = Some(cwd);
            let asked = Permission {
                cwd,
                ..asked("Bash", r#"{"command":"rm -rf build"}"#)
            };
            request(&asked)
        };
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            told(home.join("a\n\u{202e}b").to_str().unwrap().into()),
            ["in ~/a\\u{a}\\u{202e}b", "command: rm -rf build"]
        );
        let long = told(format!("/{}end", "deep/".repeat(100)));
        assert!(long[0].starts_with("in …") && long[0].ends_with("/deep/end"));
        assert_eq!(long[0].chars().count(), 3 + LONGEST_FOLDER);
    }

    #[test]
    fn a_request_shows_all_of_its_input_and_everything_that_would_hide() {
        let input = r#"{"description":"tidy","command":"ls \u202e\u001b[8m\nfile_path: /safe\r\n\trm \u200b-rf"}"#;
        assert_eq!(
            request(&asked("Bash", input)),
            [
                "command:",
                "  ls \\u{202e}\\u{1b}[8m",
                "  file_path: /safe\\u{d}",
                "  \trm \\u{200b}-rf",
                "description: tidy",
            ]
        );
        let edit = r#"{"new_string":"b\nc","file_path":"/x","old_string":"a","replace_all":false}"#;
        assert_eq!(
            request(&asked("Edit", edit)),
            [
                "file_path: /x",
                "old_string:",
                "- a",
                "new_string:",
                "+ b",
                "+ c",
                "replace_all: false"
            ]
        );
        assert_eq!(request(&asked("X", "not json\u{7}")), ["not json\\u{7}"]);
        assert_eq!(lines("a\n\tb"), ["a", "\tb"]);
        assert_eq!(visible("rm a\u{fe01}b"), "rm a\\u{fe01}b");
        assert_eq!(visible("한글 é 👨‍👩‍👧"), "한글 é 👨\\u{200d}👩\\u{200d}👧");
    }
}
