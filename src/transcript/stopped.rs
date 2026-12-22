//! Whether a turn was interrupted, by what its record says.
use super::{Event, Kind, excerpt};
use std::{
    io,
    path::{Path, PathBuf},
};

/// A record from its present last line on.
pub struct Stopped {
    path: PathBuf,
    kind: Kind,
    from: u64,
    /// So many interruptions were there already.
    before: usize,
}

impl Stopped {
    pub fn from_now(path: &Path, kind: Kind) -> io::Result<Self> {
        let (lines, _) = excerpt::last(path, kind, 1)?;
        let mut stopped = Self {
            path: path.to_owned(),
            kind,
            from: lines.last().map_or(0, |line| line.at),
            before: 0,
        };
        stopped.before = stopped.count()?;
        Ok(stopped)
    }

    fn count(&self) -> io::Result<usize> {
        let (lines, _) = excerpt::from(&self.path, self.kind, self.from, 1000)?;
        let events = lines.iter().flat_map(|line| line.events.iter().flatten());
        let stop = |event: &&Event| matches!(event, Event::Note(note) if note == "Interrupted");
        Ok(events.filter(stop).count())
    }

    /// Whether the agent wrote since then that its turn was interrupted.
    pub fn seen(&self) -> io::Result<bool> {
        Ok(self.count()? > self.before)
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
