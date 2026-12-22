//! Lines of a text that GitLab carries out when it is sent, such as `/merge`.
//! GitHub has no such lines.
use crate::{Act, Kind};

/// A run of at least three `` ` `` or `~` that starts or ends a block of code.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let start = line.trim_start_matches(' ');
    let mark = start.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = start.trim_start_matches(mark);
    let long = start.len() - rest.len();
    let code = line.len() - start.len() < 4 && long >= 3;
    (code && !(mark == '`' && rest.contains('`'))).then_some((mark, long, rest))
}

/// `/word`, alone or before a space. Every such word counts, as the list on
/// the service grows, and a path has another slash.
fn acts(line: &str) -> bool {
    let word = line
        .strip_prefix('/')
        .and_then(|l| l.split([' ', '\t']).next());
    word.is_some_and(|w| {
        w.starts_with(|c: char| c.is_ascii_alphabetic())
            && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn actions(text: &str) -> Vec<String> {
    // The service takes these out before it looks.
    let text = text.replace('\r', "");
    let lines: Vec<_> = text.lines().collect();
    let mut found = vec![];
    let mut at = 0;
    while at < lines.len() {
        if let Some((mark, long, _)) = fence(lines[at]) {
            let ends = |line: &&str| {
                fence(line)
                    .is_some_and(|(m, l, rest)| m == mark && l >= long && rest.trim().is_empty())
            };
            // A block without an end is not trusted to hide anything.
            if let Some(end) = lines[at + 1..].iter().position(ends) {
                at += end + 2;
                continue;
            }
        }
        if acts(lines[at]) {
            found.push(lines[at].trim_end().to_owned());
        }
        at += 1;
    }
    found
}

impl Act {
    /// The lines of its text that do something on the service when it is sent.
    pub fn quick_actions(&self, kind: Kind) -> Vec<String> {
        match self {
            _ if kind != Kind::GitLab => vec![],
            Self::Create(draft) => actions(&draft.body),
            Self::Comment { body } | Self::Reply { body, .. } => actions(body),
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_begins_with_an_action_counts_outside_of_code() {
        let text = "Done.\n/merge\n\r/close  \n/label ~bug ~\"to do\"\n/Assign_reviewer @ann\n";
        let all = [
            "/merge",
            "/close",
            "/label ~bug ~\"to do\"",
            "/Assign_reviewer @ann",
        ];
        assert_eq!(actions(text), all);
        for none in [
            "see /merge",
            " /merge",
            "/usr/bin/env",
            "/tmp/a is full",
            "/",
            "// comment",
            "> /merge",
            "```\n/merge\n```",
            "~~~ sh\n/merge\n```\n/close\n~~~",
            "````\n```\n/merge\n````",
        ] {
            assert_eq!(actions(none), [""; 0], "{none}");
        }
        assert_eq!(actions("```\n/a\n```\n/close"), ["/close"]);
        assert_eq!(actions("```\n/close"), ["/close"], "no end");
        assert_eq!(actions("```a``` b\n/close\n```"), ["/close"], "no block");
    }

    #[test]
    fn only_a_text_for_gitlab_has_actions() {
        let act = Act::Comment {
            body: "/close".into(),
        };
        assert_eq!(act.quick_actions(Kind::GitLab), ["/close"]);
        assert!(act.quick_actions(Kind::GitHub).is_empty());
        assert!(Act::Close.quick_actions(Kind::GitLab).is_empty());
    }
}
