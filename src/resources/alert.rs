//! A mark when memory or a disk gets short. It reads two numbers now and then
//! and does nothing but tell.
use super::{Space, disk, platform, size};
use crate::{
    App,
    background::{Job, Pace},
    settings::{Kind, Preferences, Setting},
};
use std::{collections::HashSet, path::PathBuf, time::Duration};

pub const MEMORY: Setting = Setting {
    key: "memory_alert",
    name: "Low memory",
    description: "Show a mark when less memory than this is available.",
    kind: Kind::Choice {
        values: &["off", "5%", "10%", "20%"],
        labels: &["Off", "5%", "10%", "20%"],
    },
    default: 1,
};
pub const DISK: Setting = Setting {
    key: "disk_alert",
    name: "Low disk",
    description: "Show a mark when a disk with a worktree has less room than this, or than a tenth of a small one.",
    kind: Kind::Choice {
        values: &["off", "2GB", "5GB", "20GB"],
        labels: &["Off", "2 GB", "5 GB", "20 GB"],
    },
    default: 2,
};

const GB: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kinds {
    Memory,
    Disk,
}

pub const KINDS: [Kinds; 2] = [Kinds::Memory, Kinds::Disk];

impl Kinds {
    /// Below how many free bytes to tell. None when it is off.
    fn limit(self, prefs: &Preferences, total: u64) -> Option<u64> {
        match self {
            Self::Memory => {
                let percent = [0, 5, 10, 20][prefs.choice(&MEMORY)];
                (percent > 0).then(|| total / 100 * percent)
            }
            Self::Disk => {
                let limit = [0, 2, 5, 20][prefs.choice(&DISK)] * GB;
                // A small disk would be short for ever.
                (limit > 0).then(|| limit.min(total / 10))
            }
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Memory => "Memory",
            Self::Disk => "Disk",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Short {
    pub space: Space,
    /// A folder on the disk, None for memory.
    pub place: Option<PathBuf>,
    /// The number of the disk. Its first worktree can be another one next time.
    device: u64,
}

impl Short {
    pub fn memory(space: Space) -> Self {
        Self {
            space,
            place: None,
            device: 0,
        }
    }
}

/// The state of one alert.
#[derive(Debug, Default)]
struct One {
    short: Option<Short>,
    /// What was free when the user dismissed it, and where.
    dismissed: Option<Short>,
}

impl One {
    /// Take a new reading with its limit. A reading just above the limit does
    /// not end an alert, or it would come and go.
    fn update(&mut self, reading: Option<Short>, limit: Option<u64>) {
        let (Some(reading), Some(limit)) = (reading, limit) else {
            *self = Self::default();
            return;
        };
        let known = self.short.is_some() || self.dismissed.is_some();
        let limit = if known { limit / 4 * 5 } else { limit };
        if reading.space.free >= limit {
            *self = Self::default();
            return;
        }
        // Worse means half of what was left then, or another disk.
        let again = self.dismissed.as_ref().is_none_or(|then| {
            reading.space.free <= then.space.free / 2 || reading.device != then.device
        });
        if again {
            self.dismissed = None;
            self.short = Some(reading);
        }
    }

    fn dismiss(&mut self) {
        if self.short.is_some() {
            self.dismissed = self.short.take();
        }
    }
}

#[derive(Debug, Default)]
pub struct Alerts([One; 2]);

impl Alerts {
    pub fn get(&self, kind: Kinds) -> Option<&Short> {
        self.0[kind as usize].short.as_ref()
    }

    pub fn dismiss(&mut self, kind: Kinds) {
        self.0[kind as usize].dismiss();
    }

    /// For the status bar: what is short and how much is left.
    pub fn mark(&self) -> Option<String> {
        let mut short = KINDS.iter().filter_map(|k| Some((k, self.get(*k)?)));
        let (kind, first) = short.next()?;
        Some(match short.next() {
            Some(_) => "! Memory, disk".into(),
            None => format!("! {} {}", kind.word(), size(first.space.free)),
        })
    }

    fn update(&mut self, prefs: &Preferences, readings: [Option<Short>; 2]) -> bool {
        let before = self.mark();
        for ((kind, one), reading) in KINDS.iter().zip(&mut self.0).zip(readings) {
            let limit = reading.as_ref().map(|r| kind.limit(prefs, r.space.total));
            one.update(reading, limit.flatten());
        }
        self.mark() != before
    }
}

/// Asks the system for the free memory and for the room on the disks of the
/// worktrees.
pub struct AlertJob {
    memory: bool,
    roots: Vec<PathBuf>,
}

impl Job for AlertJob {
    type Reply = [Option<Short>; 2];
    const PACE: Pace = Pace::fixed(Duration::from_secs(30));

    fn visible(app: &App) -> Option<Self> {
        let on = |setting| app.preferences.choice(setting) != 0;
        let job = Self {
            memory: on(&MEMORY),
            roots: if on(&DISK) { app.roots.clone() } else { vec![] },
        };
        let shown = KINDS.iter().any(|k| app.resources.alerts.get(*k).is_some());
        (job.memory || !job.roots.is_empty() || shown).then_some(job)
    }

    fn read(self) -> Self::Reply {
        let memory = self.memory.then(platform::memory).flatten();
        [memory.map(Short::memory), fullest(self.roots)]
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.resources.alerts.update(&app.preferences, reply)
    }
}

/// The disk with the least room. Worktrees of one disk need one question.
fn fullest(roots: Vec<PathBuf>) -> Option<Short> {
    use std::os::unix::fs::MetadataExt;
    let mut seen = HashSet::new();
    let disks = roots.into_iter().filter_map(|root| {
        let device = root.metadata().ok()?.dev();
        seen.insert(device).then_some(())?;
        Some(Short {
            space: disk::space(&root)?,
            device,
            place: Some(root),
        })
    });
    disks.min_by_key(|s| s.space.free)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(free: u64) -> Option<Short> {
        let space = Space { free, total: 1000 };
        Some(Short::memory(space))
    }

    #[test]
    fn a_dismissed_alert_returns_only_when_it_gets_worse_or_after_it_was_over() {
        let mut one = One::default();
        let look = |one: &mut One, free| {
            one.update(short(free), Some(100));
            one.short.is_some()
        };
        assert!(!look(&mut one, 100));
        assert!(look(&mut one, 99));
        assert!(look(&mut one, 110), "just above the limit is no end");
        assert!(look(&mut one, 90));
        one.dismiss();
        for free in [90, 60, 46, 120, 90] {
            assert!(!look(&mut one, free), "{free}");
        }
        assert!(look(&mut one, 45), "half of what was left");
        one.dismiss();
        assert!(!look(&mut one, 23));
        assert!(!look(&mut one, 130), "over");
        assert!(look(&mut one, 80), "a new shortage");
        // Turned off, or not readable any more.
        one.update(short(1), None);
        assert!(one.short.is_none());
    }

    #[test]
    fn another_disk_is_another_alert_and_another_worktree_is_not() {
        let on = |place: &str, device, free| {
            let mut s = short(free).unwrap();
            (s.place, s.device) = (Some(place.into()), device);
            Some(s)
        };
        let mut one = One::default();
        one.update(on("/a", 1, 90), Some(100));
        one.dismiss();
        // A worktree that comes first in the list now.
        one.update(on("/a-new", 1, 85), Some(100));
        assert_eq!(one.short, None);
        one.update(on("/b", 2, 80), Some(100));
        assert_eq!(one.short, on("/b", 2, 80));
    }

    #[test]
    fn the_settings_decide_what_is_short() {
        let mut prefs = Preferences::default();
        let limit = |prefs: &Preferences, k: Kinds| k.limit(prefs, 200 * GB);
        assert_eq!(limit(&prefs, Kinds::Memory), Some(200 * GB / 100 * 5));
        assert_eq!(limit(&prefs, Kinds::Disk), Some(5 * GB));
        assert_eq!(Kinds::Disk.limit(&prefs, 20 * GB), Some(2 * GB));
        prefs.choose(&MEMORY, 0);
        prefs.choose(&DISK, 0);
        assert_eq!(limit(&prefs, Kinds::Memory), None);
        assert_eq!(limit(&prefs, Kinds::Disk), None);
        let mut alerts = Alerts::default();
        let mut prefs = Preferences::default();
        assert!(alerts.update(&prefs, [short(10), short(10)]));
        assert_eq!(alerts.mark().unwrap(), "! Memory, disk");
        alerts.dismiss(Kinds::Memory);
        assert_eq!(alerts.mark().unwrap(), "! Disk 10 B");
        prefs.choose(&DISK, 0);
        assert!(alerts.update(&prefs, [short(10), None]));
        assert_eq!(alerts.mark(), None);
    }
}
