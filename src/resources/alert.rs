//! A mark when memory or a disk gets short. It reads a few numbers now and then
//! and does nothing but tell.
use super::{Space, disk, platform, size};
use crate::{
    App,
    background::{Job, Pace},
    settings::{self, Preferences, Setting},
};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, mpsc},
    thread,
    time::Duration,
};

pub const MEMORY: Setting = Setting {
    key: "memory_alert",
    name: "Low memory",
    description: "Show a mark when less memory than this is available.",
    kind: settings::Kind::Choice {
        values: &["off", "5%", "10%", "20%"],
        labels: &["Off", "5%", "10%", "20%"],
    },
    default: 1,
};
pub const DISK: Setting = Setting {
    key: "disk_alert",
    name: "Low disk",
    description: "Show a mark when a disk with a worktree has less room than this, or than a tenth of a small one.",
    kind: settings::Kind::Choice {
        values: &["off", "2GB", "5GB", "20GB"],
        labels: &["Off", "2 GB", "5 GB", "20 GB"],
    },
    default: 2,
};

const GB: u64 = 1 << 30;

/// What can get short. Every disk has an alert of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Memory,
    /// The number of the disk. A worktree on it can come and go.
    Disk(u64),
}

impl Kind {
    /// Below how many free bytes to tell. None when it is off.
    fn limit(self, prefs: &Preferences, total: u64) -> Option<u64> {
        match self {
            Self::Memory => {
                let percent = [0, 5, 10, 20][prefs.choice(&MEMORY)];
                (percent > 0).then(|| total / 100 * percent)
            }
            Self::Disk(_) => {
                let limit = [0, 2, 5, 20][prefs.choice(&DISK)] * GB;
                // A small disk would be short for ever.
                (limit > 0).then(|| limit.min(total / 10))
            }
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Memory => "Memory",
            Self::Disk(_) => "Disk",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Short {
    pub space: Space,
    /// A folder on the disk, None for memory.
    pub place: Option<PathBuf>,
}

/// The state of one alert.
#[derive(Debug, Default)]
struct One {
    short: Option<Short>,
    /// What was free when the user dismissed it.
    dismissed: Option<u64>,
}

impl One {
    /// Take a new reading with its limit. A reading just above the limit does
    /// not end an alert, or it would come and go.
    fn update(&mut self, reading: Short, limit: u64) {
        let known = self.short.is_some() || self.dismissed.is_some();
        let limit = if known { limit / 4 * 5 } else { limit };
        if reading.space.free >= limit {
            *self = Self::default();
            return;
        }
        // Worse means half of what was left then.
        let then = self.dismissed;
        if then.is_none_or(|then| reading.space.free <= then / 2) {
            self.dismissed = None;
            self.short = Some(reading);
        }
    }

    fn dismiss(&mut self) {
        if let Some(short) = self.short.take() {
            self.dismissed = Some(short.space.free);
        }
    }
}

#[derive(Debug, Default)]
pub struct Alerts(BTreeMap<Kind, One>);

impl Alerts {
    /// What is short now, memory first.
    pub fn all(&self) -> impl Iterator<Item = (Kind, &Short)> {
        let all = self.0.iter();
        all.filter_map(|(kind, one)| Some((*kind, one.short.as_ref()?)))
    }

    pub fn dismiss(&mut self, kind: Kind) {
        if let Some(one) = self.0.get_mut(&kind) {
            one.dismiss();
        }
    }

    /// For the status bar: what is short and how much is left.
    pub fn mark(&self) -> Option<String> {
        let all: Vec<_> = self.all().collect();
        Some(match all[..] {
            [] => return None,
            [(kind, short)] => format!("! {} {}", kind.word(), size(short.space.free)),
            [(Kind::Memory, _), _] => "! Memory, disk".into(),
            [(Kind::Memory, _), ..] => "! Memory, disks".into(),
            _ => format!("! {} disks", all.len()),
        })
    }

    /// Take the readings of memory or of all disks. What cannot be read any
    /// more has no alert. True when there is something else to show.
    fn update(&mut self, prefs: &Preferences, memory: bool, readings: Readings) -> bool {
        let shown = |alerts: &Self| alerts.all().map(|(kind, _)| kind).collect::<Vec<_>>();
        let before = (self.mark(), shown(self));
        self.0.retain(|kind, _| {
            (*kind == Kind::Memory) != memory || readings.iter().any(|(k, _)| k == kind)
        });
        for (kind, reading) in readings {
            match kind.limit(prefs, reading.space.total) {
                Some(limit) => self.0.entry(kind).or_default().update(reading, limit),
                None => _ = self.0.remove(&kind),
            }
        }
        (self.mark(), shown(self)) != before
    }
}

pub type Readings = Vec<(Kind, Short)>;

const PACE: Pace = Pace::fixed(Duration::from_secs(30));

/// Asks the system for the free memory. The disks have a job of their own,
/// since a network folder can keep that one waiting.
pub struct MemoryJob(bool);

impl Job for MemoryJob {
    type Reply = Readings;
    const PACE: Pace = PACE;

    fn visible(app: &App) -> Option<Self> {
        let on = app.preferences.choice(&MEMORY) != 0;
        let shown = app.resources.alerts.0.contains_key(&Kind::Memory);
        (on || shown).then_some(Self(on))
    }

    fn read(self) -> Self::Reply {
        let space = self.0.then(platform::memory).flatten();
        let reading = space.map(|space| (Kind::Memory, Short { space, place: None }));
        reading.into_iter().collect()
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.resources.alerts.update(&app.preferences, true, reply)
    }
}

/// Asks for the room on the disks of the worktrees.
pub struct DiskJob(Vec<PathBuf>);

impl Job for DiskJob {
    type Reply = Readings;
    const PACE: Pace = PACE;

    fn visible(app: &App) -> Option<Self> {
        let on = app.preferences.choice(&DISK) != 0;
        let roots = if on { app.roots.clone() } else { vec![] };
        let mut known = app.resources.alerts.0.keys();
        let shown = known.any(|kind| *kind != Kind::Memory);
        (!roots.is_empty() || shown).then_some(Self(roots))
    }

    fn read(self) -> Self::Reply {
        static STUCK: LazyLock<Stuck> = LazyLock::new(Stuck::default);
        disks(self.0, &STUCK, PATIENCE, room)
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.resources.alerts.update(&app.preferences, false, reply)
    }
}

/// A disk answers at once. A folder of a server that is gone may never do.
const PATIENCE: Duration = Duration::from_secs(2);

/// Folders with a thread that still waits for them.
type Stuck = Arc<Mutex<HashSet<PathBuf>>>;

type Room = fn(&Path, &mut HashSet<u64>) -> Option<(Kind, Short)>;

/// None for another folder of a disk that has been read.
fn room(root: &Path, seen: &mut HashSet<u64>) -> Option<(Kind, Short)> {
    use std::os::unix::fs::MetadataExt;
    let device = root.metadata().ok()?.dev();
    seen.insert(device).then_some(())?;
    let space = disk::space(root)?;
    let place = Some(root.to_owned());
    Some((Kind::Disk(device), Short { space, place }))
}

/// Read each disk once. A folder that does not answer keeps its thread and is
/// left out until it does, so there is never more than one thread for it.
fn disks(mut roots: Vec<PathBuf>, stuck: &Stuck, patience: Duration, room: Room) -> Readings {
    let mut found = Readings::new();
    loop {
        {
            let stuck = stuck.lock().unwrap();
            roots.retain(|root| !stuck.contains(root));
        }
        if roots.is_empty() {
            return found;
        }
        let (send, answers) = mpsc::channel();
        let (left, shared) = (roots.clone(), stuck.clone());
        let mut seen: HashSet<_> = found
            .iter()
            .filter_map(|(kind, _)| match kind {
                Kind::Disk(device) => Some(*device),
                Kind::Memory => None,
            })
            .collect();
        thread::spawn(move || {
            for root in left {
                let answer = room(&root, &mut seen);
                // Under the lock, so that an answer is either taken or known
                // to be late.
                let mut stuck = shared.lock().unwrap();
                if send.send(answer).is_err() {
                    // Nobody waited so long. It can be asked again.
                    stuck.remove(&root);
                    return;
                }
            }
        });
        while !roots.is_empty() {
            match answers.recv_timeout(patience) {
                Ok(answer) => {
                    found.extend(answer);
                    roots.remove(0);
                }
                Err(_) => break,
            }
        }
        if let Some(root) = roots.first().cloned() {
            let mut stuck = stuck.lock().unwrap();
            if let Ok(answer) = answers.try_recv() {
                found.extend(answer);
                roots.remove(0);
            } else {
                stuck.insert(root);
            }
            drop(answers);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(free: u64) -> Short {
        Short {
            space: Space { free, total: 1000 },
            place: None,
        }
    }

    #[test]
    fn a_dismissed_alert_returns_only_when_it_gets_worse_or_after_it_was_over() {
        let mut one = One::default();
        let look = |one: &mut One, free| {
            one.update(short(free), 100);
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
    }

    #[test]
    fn every_disk_that_gets_short_is_told_and_dismissed_by_itself() {
        let prefs = Preferences::default();
        let mut alerts = Alerts::default();
        let look = |alerts: &mut Alerts, disks: &[(u64, u64)]| {
            let reading = |(device, free): &(u64, u64)| (Kind::Disk(*device), short(*free));
            alerts.update(&prefs, false, disks.iter().map(reading).collect())
        };
        assert!(look(&mut alerts, &[(1, 10), (2, 500)]));
        alerts.dismiss(Kind::Disk(1));
        assert_eq!(alerts.mark(), None);
        // The other one has more room left than the one that was dismissed.
        assert!(look(&mut alerts, &[(1, 10), (2, 90)]));
        assert_eq!(alerts.mark().unwrap(), "! Disk 90 B");
        assert!(look(&mut alerts, &[(1, 5), (2, 90)]));
        assert_eq!(alerts.mark().unwrap(), "! 2 disks");
        alerts.dismiss(Kind::Disk(2));
        assert_eq!(
            alerts.all().map(|(k, _)| k).collect::<Vec<_>>(),
            [Kind::Disk(1)]
        );
        // It has no worktree any more. The readings of memory change no disk.
        assert!(!alerts.update(&prefs, true, vec![]));
        assert!(look(&mut alerts, &[(2, 90)]));
        assert_eq!(alerts.mark(), None);
    }

    #[test]
    fn a_folder_that_does_not_answer_holds_up_no_other_disk() {
        static GATE: Mutex<()> = Mutex::new(());
        fn room(root: &Path, _: &mut HashSet<u64>) -> Option<(Kind, Short)> {
            let number = root.to_str()?.parse().ok()?;
            if number == 2 {
                drop(GATE.lock());
            }
            Some((Kind::Disk(number), short(10)))
        }
        let look = |stuck: &Stuck| {
            let roots = ["1", "2", "3"].map(PathBuf::from).into();
            let found = disks(roots, stuck, Duration::from_millis(200), room);
            found.into_iter().map(|(kind, _)| kind).collect::<Vec<_>>()
        };
        let stuck = Stuck::default();
        let hangs = GATE.lock().unwrap();
        for _ in 0..2 {
            assert_eq!(look(&stuck), [Kind::Disk(1), Kind::Disk(3)]);
            assert_eq!(stuck.lock().unwrap().len(), 1);
        }
        drop(hangs);
        while !stuck.lock().unwrap().is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(look(&stuck), [1, 2, 3].map(Kind::Disk));
    }

    #[test]
    fn the_settings_decide_what_is_short() {
        let mut prefs = Preferences::default();
        let limit = |prefs: &Preferences, k: Kind| k.limit(prefs, 200 * GB);
        assert_eq!(limit(&prefs, Kind::Memory), Some(200 * GB / 100 * 5));
        assert_eq!(limit(&prefs, Kind::Disk(1)), Some(5 * GB));
        assert_eq!(Kind::Disk(1).limit(&prefs, 20 * GB), Some(2 * GB));
        prefs.choose(&MEMORY, 0);
        prefs.choose(&DISK, 0);
        assert_eq!(limit(&prefs, Kind::Memory), None);
        assert_eq!(limit(&prefs, Kind::Disk(1)), None);
        let mut alerts = Alerts::default();
        let mut prefs = Preferences::default();
        assert!(alerts.update(&prefs, true, vec![(Kind::Memory, short(10))]));
        assert!(alerts.update(&prefs, false, vec![(Kind::Disk(1), short(10))]));
        assert_eq!(alerts.mark().unwrap(), "! Memory, disk");
        alerts.dismiss(Kind::Memory);
        assert_eq!(alerts.mark().unwrap(), "! Disk 10 B");
        prefs.choose(&DISK, 0);
        assert!(alerts.update(&prefs, false, vec![(Kind::Disk(1), short(10))]));
        assert_eq!(alerts.mark(), None);
    }
}
