//! What a program prints, as lines to show. Bounded, without control codes.
use std::collections::VecDeque;

const FIRST: usize = 500;
const LAST: usize = 5000;
const WIDTH: usize = 16 * 1024;

#[derive(Default)]
pub struct Output {
    first: Vec<String>,
    last: VecDeque<String>,
    left_out: usize,
    /// The bytes since the last line break.
    open: Vec<u8>,
    /// Counts what was added, to notice changes.
    pub version: u64,
}

impl Output {
    pub fn push(&mut self, bytes: &[u8]) {
        self.version += 1;
        for part in bytes.split_inclusive(|&b| b == b'\n') {
            let (text, ended) = match part.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (part, false),
            };
            let room = WIDTH.saturating_sub(self.open.len());
            self.open.extend(&text[..text.len().min(room)]);
            if ended {
                let line = plain(&std::mem::take(&mut self.open));
                self.add(line);
            }
        }
    }

    fn add(&mut self, line: String) {
        if self.first.len() < FIRST {
            self.first.push(line);
            return;
        }
        self.last.push_back(line);
        if self.last.len() > LAST {
            self.last.pop_front();
            self.left_out += 1;
        }
    }

    /// The beginning and the end, with a line about the gap between them.
    pub fn lines(&self) -> Vec<String> {
        let gap = (self.left_out > 0).then(|| format!("… {} lines left out …", self.left_out));
        let open = (!self.open.is_empty()).then(|| plain(&self.open));
        let first = self.first.iter().cloned().chain(gap);
        first.chain(self.last.iter().cloned()).chain(open).collect()
    }
}

/// A progress bar returns to the start of its line. Only its last state stays.
fn plain(bytes: &[u8]) -> String {
    let mut parts = bytes.rsplit(|&b| b == b'\r');
    let bytes = parts.find(|p| !p.is_empty()).unwrap_or_default();
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut line = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\t' => line.push_str("    "),
            '\x1b' => match chars.next() {
                Some('[') => {
                    let _ = chars.find(|c| ('@'..='~').contains(c));
                }
                // A title or link runs to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                            break;
                        }
                    }
                }
                _ => {}
            },
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_progress_and_split_characters_become_plain_lines() {
        let mut output = Output::default();
        let text = "\x1b[31mred\x1b[0m\r\n10%\r20%\r한\tx\n\x1b]8;;http://a\x1b\\link\x07 end";
        for byte in text.as_bytes() {
            output.push(&[*byte]);
        }
        assert_eq!(output.lines(), ["red", "한    x", "link end"]);
    }

    #[test]
    fn a_flood_keeps_its_beginning_and_end() {
        let mut output = Output::default();
        for i in 0..10_000 {
            output.push(format!("{i}\n").as_bytes());
        }
        let lines = output.lines();
        assert_eq!(lines.len(), FIRST + LAST + 1);
        assert_eq!((&*lines[0], &*lines[FIRST + LAST]), ("0", "9999"));
        assert_eq!(lines[FIRST], "… 4500 lines left out …");
        output.push(&vec![b'x'; 100_000]);
        assert_eq!(output.lines().last().unwrap().len(), WIDTH);
    }
}
