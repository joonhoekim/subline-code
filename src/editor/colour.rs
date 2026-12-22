//! Syntax colours that keep up with typing. A thread reads the whole text, and
//! until it answers every line keeps the colours it had, moved along with the
//! text around it.
use super::buffer::Splice;
use crate::files::{Highlight, Ink};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

type Colours = Vec<Vec<Ink>>;

pub struct Colour {
    ask: Sender<(u64, Vec<String>)>,
    answers: Receiver<(u64, Option<Colours>)>,
    /// The version that the thread is at.
    asked: Option<u64>,
    done: Option<u64>,
    lines: Colours,
    known: bool,
}

impl Colour {
    pub fn start(path: &Path) -> Self {
        let (ask, questions) = mpsc::channel::<(u64, Vec<String>)>();
        let (send, answers) = mpsc::channel();
        let path = path.to_owned();
        thread::spawn(move || {
            while let Ok((version, lines)) = questions.recv() {
                let colours = Highlight::whole(&path, &lines);
                if send.send((version, colours)).is_err() {
                    break;
                }
            }
        });
        Self {
            ask,
            answers,
            asked: None,
            done: None,
            lines: vec![],
            known: true,
        }
    }

    /// Move the colours along with lines that came or went.
    pub fn follow(&mut self, splices: Vec<Splice>, lines: &[String]) {
        for Splice { old, new } in splices {
            if old.end > self.lines.len() {
                continue;
            }
            if old.len() != new {
                let mut kept: Colours = self.lines[old.clone()].to_vec();
                // An empty line that came or went at the start has none.
                if new > kept.len() && lines.get(old.start).is_some_and(String::is_empty) {
                    kept.splice(0..0, vec![vec![]; new - kept.len()]);
                } else if new < kept.len() && kept[0].is_empty() {
                    kept.drain(..kept.len() - new);
                }
                kept.resize(new, vec![]);
                self.lines.splice(old, kept);
            }
        }
    }

    /// Take an answer and ask again if the text went on. True when the colours
    /// changed.
    pub fn poll(&mut self, version: u64, lines: &[String]) -> bool {
        let mut changed = false;
        if let Ok((answered, colours)) = self.answers.try_recv() {
            self.asked = None;
            self.known = colours.is_some();
            // An answer about an older text would colour the wrong letters.
            if answered == version {
                self.lines = colours.unwrap_or_default();
                self.done = Some(version);
                changed = true;
            }
        }
        if self.known && self.asked.is_none() && self.done != Some(version) {
            self.asked = Some(version);
            let _ = self.ask.send((version, lines.to_vec()));
        }
        changed
    }

    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    pub fn line(&self, line: usize) -> &[Ink] {
        self.lines.get(line).map_or(&[], Vec::as_slice)
    }
}
