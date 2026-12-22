//! The log of a job, made readable: no escape sequences, no time before each
//! line, and the place where it failed.
use crate::text;
use serde::Serialize;

/// The end of a log that is kept. The failure is nearly always there.
pub const BYTES: u64 = 4 * 1024 * 1024;

/// Lines above and below the failure to show first.
const ABOVE: usize = 60;
const BELOW: usize = 15;

/// Characters of one line. A longer one goes on in the next, so that all of
/// it can be reached and a frame never has to break megabytes.
const LINE: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Log {
    pub lines: Vec<String>,
    /// The line with the first sign of the failure.
    pub failure: Option<usize>,
    /// The beginning was too long to keep.
    pub cut: bool,
}

/// Remove escape sequences and what a carriage return wrote over.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek().is_some() => out.clear(),
            '\u{8}' => drop(out.pop()),
            '\u{1b}' => match chars.next() {
                // Parameters end with a letter or a sign from @ on.
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                // A title or an address ends with BEL or ESC \.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+' | '#' | '%' | ' ') => drop(chars.next()),
                _ => {}
            },
            '\u{9b}' => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
            c => out.push(c),
        }
    }
    text::block(&out)
}

/// `2026-01-02T03:04:05.678Z ` before a line, and what GitLab adds to it.
fn without_time(line: &str) -> &str {
    let bytes = line.as_bytes();
    let digits = |r: std::ops::Range<usize>| {
        bytes
            .get(r)
            .is_some_and(|b| b.iter().all(u8::is_ascii_digit))
    };
    if !(digits(0..4) && digits(5..7) && bytes.get(10) == Some(&b'T') && digits(11..13)) {
        return line;
    }
    let Some((time, rest)) = line.split_once('Z') else {
        return line;
    };
    if time.len() > 30 {
        return line;
    }
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    // A number for the stream, O or E, and + where a line goes on.
    match rest.as_bytes() {
        [a, b, b'O' | b'E', b' ' | b'+', ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
            &rest[4..]
        }
        [a, b, b'O' | b'E'] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => "",
        _ => rest,
    }
}

impl Log {
    pub fn read(bytes: &[u8], cut: bool) -> Self {
        let raw = String::from_utf8_lossy(bytes);
        let mut lines = vec![];
        let mut failure = None;
        let mut last = None;
        // The first line is not whole when the beginning is missing.
        for line in raw.split('\n').skip(usize::from(cut)) {
            let line = line.trim_end_matches('\r').trim_start_matches('\u{feff}');
            let line = without_time(line);
            // GitLab marks folds with an address of its own.
            let fold = line.starts_with("section_start:") || line.starts_with("section_end:");
            let line = if fold {
                line.split_once("\u{1b}[0K").map_or("", |(_, rest)| rest)
            } else {
                line
            };
            let mut line = plain(line);
            if fold && line.is_empty() || line == "##[endgroup]" {
                continue;
            }
            if let Some(rest) = line.strip_prefix("##[error]") {
                // The runner's own line comes after what the program said.
                if rest.starts_with("Process completed with exit code") {
                    last.get_or_insert(lines.len());
                } else {
                    failure.get_or_insert(lines.len());
                }
                line = format!("Error: {rest}");
            } else if line.starts_with("ERROR: Job failed") {
                last.get_or_insert(lines.len());
            } else if let Some(rest) = line.strip_prefix("##[") {
                // group, command, warning and the like
                if let Some((_, rest)) = rest.split_once(']') {
                    line = rest.to_owned();
                }
            }
            while let Some((at, _)) = line.char_indices().nth(LINE) {
                let rest = line.split_off(at);
                lines.push(std::mem::replace(&mut line, rest));
            }
            lines.push(line);
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        Self {
            failure: failure.or(last),
            lines,
            cut,
        }
    }

    /// The lines to show first: those around the failure, or the end.
    pub fn excerpt(&self) -> std::ops::Range<usize> {
        let all = self.lines.len();
        match self.failure {
            Some(at) => at.saturating_sub(ABOVE)..all.min(at + BELOW),
            None => all.saturating_sub(ABOVE + BELOW)..all,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_of_github_loses_times_and_marks_and_names_the_failure() {
        let mut raw = String::from("\u{feff}2026-01-02T03:04:05.1234567Z ##[group]Run cargo\n");
        for i in 0..200 {
            raw += &format!("2026-01-02T03:04:05.1234567Z line {i}\n");
        }
        raw += "2026-01-02T03:04:05.1234567Z \u{1b}[31merror\u{1b}[0m: \u{1b}]8;;https://x\u{7}bad\u{1b}]8;;\u{7} 한글\r\n";
        raw += "2026-01-02T03:04:05.1234567Z ##[endgroup]\n";
        raw += "2026-01-02T03:04:05.1234567Z ##[error]Process completed with exit code 1.\n";
        raw += "2026-01-02T03:04:05.1234567Z Cleaning up\n";
        let log = Log::read(raw.as_bytes(), false);
        assert_eq!(log.lines[0], "Run cargo");
        assert_eq!(log.lines[201], "error: bad 한글");
        assert_eq!(log.failure, Some(202));
        assert_eq!(log.lines[202], "Error: Process completed with exit code 1.");
        assert_eq!(log.excerpt(), 142..204);
        // A message of the program itself comes before the runner's.
        let raw = "##[error]src/a.rs:1 bad\nmore\n##[error]Process completed with exit code 1.";
        assert_eq!(Log::read(raw.as_bytes(), false).failure, Some(0));
    }

    #[test]
    fn a_log_of_gitlab_loses_folds_and_overwritten_progress() {
        let raw = "2026-01-02T03:04:05.123456Z 00O \u{1b}[0KRunning\n\
            section_start:1700000000:build[collapsed=true]\r\u{1b}[0KBuild it\n\
            10%\r50%\r100% done\nsection_end:1700000000:build\r\u{1b}[0K\n\
            2026-01-02T03:04:05.123456Z 01E+tail\n\
            ERROR: Job failed: exit code 1\n\n";
        let log = Log::read(raw.as_bytes(), false);
        assert_eq!(
            log.lines,
            [
                "Running",
                "Build it",
                "100% done",
                "tail",
                "ERROR: Job failed: exit code 1"
            ]
        );
        assert_eq!(log.failure, Some(4));
    }

    #[test]
    fn a_cut_log_starts_at_a_whole_line_and_no_sequence_survives() {
        let log = Log::read(
            b"lf of a line\nnext\x1b[2J\x1b(B\x1bP1;2|x\x1b\\!\x9b\n",
            true,
        );
        assert_eq!(log.lines, ["next!\u{fffd}"]);
        assert_eq!((log.failure, log.excerpt()), (None, 0..1));
        assert!(Log::read(b"", false).lines.is_empty());
        let long = Log::read("한".repeat(2 * LINE + 1).as_bytes(), false);
        let sizes: Vec<_> = long.lines.iter().map(|l| l.chars().count()).collect();
        assert_eq!(sizes, [LINE, LINE, 1]);
    }
}
