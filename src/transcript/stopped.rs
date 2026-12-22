//! Whether a turn was interrupted, by what its record says.
use super::{Event, Kind, reader::Record};
use std::{
    io,
    path::{Path, PathBuf},
};

/// A record from its present end on.
pub struct Stopped {
    path: PathBuf,
    kind: Kind,
    from: u64,
}

impl Stopped {
    pub fn from_now(path: &Path, kind: Kind) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            kind,
            from: Record::open(path)?.complete()?,
        })
    }

    /// Whether the agent wrote since then that its turn was interrupted.
    pub fn seen(&self) -> io::Result<bool> {
        let (_, lines) = Record::open(&self.path)?.newer(self.from, self.kind.format())?;
        let mut events = lines.iter().flat_map(|line| line.events.iter().flatten());
        Ok(events.any(|event| matches!(event, Event::Note(note) if note == "Interrupted")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Write};

    #[test]
    fn only_an_interruption_after_the_start_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let mut file = File::create(&path).unwrap();
        let stop =
            r#"{"type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}}"#;
        writeln!(file, "{stop}").unwrap();
        let stopped = Stopped::from_now(&path, Kind::Codex).unwrap();
        assert!(!stopped.seen().unwrap());
        write!(file, "{stop}").unwrap();
        assert!(!stopped.seen().unwrap(), "half a line");
        writeln!(file).unwrap();
        assert!(stopped.seen().unwrap());
    }
}
