//! Start a run. A run is claimed first, under the lock of its automation, so
//! that two schedulers cannot both start it. The rest happens without the
//! lock: the check, a worktree where the run gets its own, and a session.
use super::{
    definition::{Definition, Overlap, Program},
    push,
    runs::{Hold, Outcome, Run},
    store::Store,
    supervise::Work,
};
use crate::{
    add,
    agents::options,
    create,
    include::Progress,
    project_settings::{Script, Settings, Stores},
    projects::{self, Tree},
    remove, sessions, setup,
};
use jiff::{Timestamp, tz::TimeZone};
use std::{
    env,
    io::{Read, Seek, SeekFrom},
    os::unix::process::{CommandExt, ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

const CHECK: Duration = Duration::from_secs(60);
/// For all that comes before the session: the check and the worktree.
const PREPARATION: Duration = Duration::from_secs(10 * 60);
/// How often a preparation looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(500);
/// A program has 10 seconds to end before it is killed.
const STOP: Duration = Duration::from_secs(15);

/// A run that is this process's to start.
pub struct Claim {
    store: Store,
    definition: Definition,
    pub id: u64,
    manual: bool,
    hold: Hold,
    limit: Duration,
}

/// What a session needs to begin.
struct Ready {
    work: Work,
    root: PathBuf,
    vars: Vec<Vec<u8>>,
}

impl Claim {
    pub fn new(store: &Store, definition: Definition, id: u64, hold: Hold) -> Self {
        Self {
            store: store.clone(),
            definition,
            id,
            manual: false,
            hold,
            limit: PREPARATION,
        }
    }

    pub fn name(&self) -> &str {
        &self.definition.name
    }

    /// Claim a run a person asks for.
    pub fn by_hand(store: &Store, d: &Definition, now: Timestamp) -> Result<Self, String> {
        let dir = store.lock(&d.name)?;
        // It may have been removed or changed until here.
        let d = &store.load(&d.name)?;
        let mut runs = dir.runs(store)?;
        if let Some(reason) = d.full(&runs.runs) {
            return Err(format!("{reason}. End one with slc auto stop {}", d.name));
        }
        let id = runs.add(Outcome::Starting, None, now).id;
        let hold = store.hold(&d.name, id)?;
        dir.save(store, &mut runs)?;
        Ok(Self {
            manual: true,
            ..Self::new(store, d.clone(), id, hold)
        })
    }

    /// Start the claimed run. Returns its session, or None when the check
    /// says that it is not needed. The record says how it went either way.
    pub fn start(self, stores: &Stores) -> Result<Option<u64>, String> {
        let result = self.launch(stores);
        let (store, name, id) = (&self.store, &self.definition.name, self.id);
        match &result {
            Ok(Some(_)) => {}
            Ok(None) => {
                let note = "The check said that nothing is needed";
                store.update(name, id, |r| {
                    if r.outcome == Outcome::Starting {
                        r.finish(Outcome::NotNeeded, note);
                    }
                })?;
            }
            Err(e) => {
                // One that was stopped meanwhile keeps that result.
                let mut failed = false;
                store.update(name, id, |r| {
                    failed = r.outcome == Outcome::Starting;
                    if failed {
                        r.finish(Outcome::Failed, e.as_str());
                    }
                })?;
                if failed && !self.manual {
                    push::tell(store, name, id);
                }
            }
        }
        drop(self.hold);
        result
    }

    /// Runs `work` until it is done, the limit is over or someone stops the
    /// run. The record then says how it ended, also where `work` is stuck.
    fn watched<T>(
        &self,
        work: impl FnOnce(&Arc<Progress>) -> Result<T, String>,
    ) -> Result<T, String> {
        let progress = Arc::new(Progress::default());
        let end = Instant::now() + self.limit;
        let (done, over) = mpsc::channel::<()>();
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                let over = over;
                let (store, name, id) = (&self.store, &self.definition.name, self.id);
                while over.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                    let late = Instant::now() >= end;
                    if late {
                        let note = format!(
                            "The check and the worktree took over {} minutes",
                            self.limit.as_secs() / 60
                        );
                        let mut failed = false;
                        let _ = store.update(name, id, |r| {
                            failed = r.outcome == Outcome::Starting;
                            if failed {
                                r.finish(Outcome::Failed, note);
                            }
                        });
                        progress.cancel.store(true, Relaxed);
                        if failed && !self.manual {
                            push::tell(store, name, id);
                        }
                        return;
                    }
                    let runs = store.runs(name).unwrap_or_default();
                    let run = runs.iter().find(|r| r.id == id);
                    if run.is_some_and(|r| r.outcome != Outcome::Starting) {
                        progress.cancel.store(true, Relaxed);
                        return;
                    }
                }
            });
            let result = create::stoppable(&progress, || work(&progress));
            drop(done);
            result
        });
        // What the work says about being cut off is no reason of its own.
        match progress.cancel.load(Relaxed) {
            true => Err("It was ended before it began".into()),
            false => result,
        }
    }

    fn launch(&self, stores: &Stores) -> Result<Option<u64>, String> {
        let Some(ready) = self.watched(|progress| self.prepare(stores, progress))? else {
            return Ok(None);
        };
        self.open(ready).map(Some)
    }

    fn prepare(&self, stores: &Stores, progress: &Arc<Progress>) -> Result<Option<Ready>, String> {
        let (store, d) = (&self.store, &self.definition);
        if !d.folder.is_dir() {
            return Err(format!("Folder unavailable: {}", d.folder.display()));
        }
        let tree = tree(&d.folder);
        let mut settings = stores.load(&tree.project);
        let (command, own) = match &d.program {
            Program::Agent(name) => {
                let launch = options::launch(name, &d.prompt, &settings)?;
                (launch.command, launch.vars)
            }
            Program::Command(words) => (words.clone(), vec![]),
        };
        if let Some(check) = d.check.as_ref().filter(|_| !self.manual)
            && !needed(check, &d.folder, &settings, CHECK, progress)?
        {
            return Ok(None);
        }
        if d.overlap == Overlap::Replace {
            for run in store.runs(&d.name)? {
                if run.outcome.going() && run.id != self.id {
                    stop(store, &d.name, &run)?;
                }
            }
        }
        // Tidying up is a help. It never keeps a run from starting.
        let _ = retire(store, d);
        tidy(store, d, stores, progress);

        let mut work = Work {
            command,
            setup: None,
            seconds: d.limit as u64 * 60,
            agent: matches!(d.program, Program::Agent(_)),
        };
        let mut place = tree.clone();
        place.root.clone_from(&d.folder);
        let mut vars = vec![];
        if d.fresh {
            place = self.worktree(&tree, &settings, stores, progress)?;
            settings = stores.load(&tree.project);
            if let Script::Ready(text) = settings.script("setup") {
                work.setup = Some(text);
                vars = setup::variables(&place);
            }
        }
        vars.extend(settings.environment());
        vars.extend(own);
        Ok(Some(Ready {
            work,
            root: place.root,
            vars,
        }))
    }

    fn open(&self, ready: Ready) -> Result<u64, String> {
        let (store, d) = (&self.store, &self.definition);
        let Ready { work, root, vars } = ready;
        let folder = root.to_string_lossy().into_owned();
        work.save(store, &d.name, self.id)?;
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.into_os_string().into_string();
        let exe = exe.map_err(|_| "Executable path is not UTF-8")?;
        let start = sessions::Start {
            name: Some(format!("{}-{}", d.name, self.id)),
            command: vec![exe, "__auto".into(), d.name.clone(), self.id.to_string()],
            vars: &vars,
        };
        // Written first: the session may be faster than this process.
        let mut wanted = false;
        store.update(&d.name, self.id, |r| {
            wanted = r.outcome == Outcome::Starting;
            r.folder = Some(folder);
            r.launched = Some(Timestamp::now().as_second());
        })?;
        if !wanted {
            return Err("It was stopped before it began".into());
        }
        let session = sessions::start(&root, start);
        let session = session.map_err(|e| format!("Could not start a session · {e}"))?;
        store.update(&d.name, self.id, |r| {
            r.session = Some(session);
            // Starting the daemon can take a while.
            r.launched = Some(Timestamp::now().as_second());
        })?;
        Ok(session)
    }

    fn worktree(
        &self,
        tree: &Tree,
        settings: &Settings,
        stores: &Stores,
        progress: &Arc<Progress>,
    ) -> Result<Tree, String> {
        let d = &self.definition;
        if !tree.git {
            return Err("A new worktree for each run needs a Git repository".into());
        }
        if settings.unapproved("setup").is_some() {
            return Err(
                "The setup command in .slc.toml is not approved. Read it with \
                 slc project settings approve setup"
                    .into(),
            );
        }
        let day = TimeZone::system().to_datetime(Timestamp::now());
        let day = day.strftime("%Y%m%d-%H%M");
        let mut request = add::Request::new(tree.clone(), stores.clone());
        let branch = format!("auto/{}-{day}-{}", d.name, self.id);
        request.branch = branch.as_str().into();
        request.base = d.base.as_deref().unwrap_or_default().into();
        let target = request.target(settings);
        let mut prepared = request.prepare()?;
        // The setup command runs in the session of the run, within its limit.
        prepared.answer("setup", None);
        prepared.answer("env", None);
        if let Some(question) = prepared.copy_question() {
            return Err(format!(
                "{question} Raise copy_limit_mb in the project's settings"
            ));
        }
        // Written first: one that is cut off, by a hook that hangs or by a
        // crash, is tidied up later like any other.
        if target.symlink_metadata().is_err() {
            self.store.update(&d.name, self.id, |r| {
                r.worktree = true;
                r.folder = Some(target.to_string_lossy().into_owned());
            })?;
        }
        let created = prepared.run(progress)?;
        self.store.update(&d.name, self.id, |r| {
            r.worktree = true;
            r.folder = Some(created.path.to_string_lossy().into_owned());
        })?;
        if let Some(failure) = created.failure {
            return Err(failure);
        }
        Ok(Tree {
            root: created.path,
            branch,
            ..tree.clone()
        })
    }
}

pub(super) fn tree(folder: &Path) -> Tree {
    let trees = projects::direct(&[folder.to_owned()]);
    let inside = trees.into_iter().filter(|t| folder.starts_with(&t.root));
    let nearest = inside.max_by_key(|t| t.root.components().count());
    nearest.unwrap_or_else(|| Tree {
        folder: None,
        project: folder.to_owned(),
        root: folder.to_owned(),
        git: false,
        branch: String::new(),
    })
}

/// Whether the check asks for a run. A check that cannot answer is an error,
/// because a silent no would stop the automation for good.
fn needed(
    text: &str,
    folder: &Path,
    settings: &Settings,
    limit: Duration,
    progress: &Progress,
) -> Result<bool, String> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let error = |e: std::io::Error| format!("Could not run the check · {e}");
    let mut output = tempfile::tempfile().map_err(error)?;
    let mut command = Command::new("sh");
    command
        .args(["-c", text])
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(output.try_clone().map_err(error)?)
        .process_group(0);
    for var in settings.environment() {
        if let Some(i) = var.iter().position(|b| *b == b'=') {
            command.env(
                OsStr::from_bytes(&var[..i]),
                OsStr::from_bytes(&var[i + 1..]),
            );
        }
    }
    let mut child = command.spawn().map_err(error)?;
    let end = Instant::now() + limit;
    let mut pause = Duration::from_millis(5);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(error)? {
            break status;
        }
        let stopped = progress.cancel.load(Relaxed);
        if stopped || Instant::now() >= end {
            // SAFETY: the child is not reaped, so its group is still its own.
            unsafe { nix::libc::killpg(child.id() as i32, nix::libc::SIGKILL) };
            let _ = child.wait();
            if stopped {
                return Err("The check was stopped".into());
            }
            return Err(format!("The check took over {} seconds", limit.as_secs()));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(250));
    };
    match status.code() {
        Some(0) => Ok(true),
        Some(code) if code < 126 => Ok(false),
        _ => {
            let length = output.seek(SeekFrom::End(0)).unwrap_or(0);
            let _ = output.seek(SeekFrom::Start(length.saturating_sub(300)));
            let mut end = vec![];
            let _ = output.take(300).read_to_end(&mut end);
            let end = String::from_utf8_lossy(&end);
            let last = end.trim().lines().last().unwrap_or_default().to_owned();
            let how = status
                .signal()
                .map_or(String::new(), |s| format!("signal {s} "));
            Err(format!("The check could not run · {how}{last}"))
        }
    }
}

/// End a run, or the session a finished agent left. Returns once it is gone.
pub fn stop(store: &Store, name: &str, run: &Run) -> Result<(), String> {
    let end = Instant::now() + STOP;
    let mut told = false;
    loop {
        let open = store.open(name, run.id);
        let runs = store.runs(name)?;
        let now = runs.iter().find(|r| r.id == run.id);
        if !open && !now.is_some_and(|r| r.outcome.going()) {
            return Ok(());
        }
        // Still at its check, its worktree or the start of its session. Each
        // of these looks at the record before it goes on.
        if now.is_some_and(|r| r.outcome == Outcome::Starting) {
            let mut stopped = false;
            store.update(name, run.id, |r| {
                stopped = r.outcome == Outcome::Starting;
                if stopped {
                    r.finish(Outcome::Stopped, "Ended before it began");
                }
            })?;
            if stopped {
                return Ok(());
            }
        }
        if let Some(pid) = now.and_then(|r| r.pid).filter(|_| open && !told) {
            // SAFETY: a signal to a process of this user. While it holds the
            // run, the number cannot belong to another one.
            unsafe { nix::libc::kill(pid as i32, nix::libc::SIGTERM) };
            told = true;
        }
        if Instant::now() >= end {
            return Err(format!("Run {} of {name} does not end", run.id));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// End the sessions that earlier runs left with a finished agent, except
/// where a person looked in since.
fn retire(store: &Store, d: &Definition) -> Result<(), String> {
    let runs = store.runs(&d.name)?;
    let left: Vec<_> = runs
        .iter()
        .filter(|r| r.end.is_some() && r.session.is_some() && store.open(&d.name, r.id))
        .collect();
    if left.is_empty() {
        return Ok(());
    }
    let mut socket = sessions::connect().map_err(|e| e.to_string())?;
    let list = sessions::list(&mut socket).map_err(|e| e.to_string())?;
    for run in left {
        let unused = list.iter().any(|s| {
            Some(s.id.0) == run.session
                && s.pid == run.pid
                && s.attached == 0
                // Ends are kept in whole seconds. In doubt it was used.
                && ((s.used_ms / 1000) as i64) < run.end.unwrap_or_default()
        });
        if unused {
            stop(store, &d.name, run)?;
        }
    }
    Ok(())
}

/// Remove the worktrees of earlier runs that left nothing behind. One with a
/// change, a commit or a session stays, and is not looked at again.
fn tidy(store: &Store, d: &Definition, stores: &Stores, progress: &Progress) {
    let runs = store.runs(&d.name).unwrap_or_default();
    for run in runs {
        let Some(folder) = run.folder.as_deref().filter(|_| run.worktree && !run.tidy) else {
            continue;
        };
        if run.outcome.going() || store.open(&d.name, run.id) {
            continue;
        }
        let project = tree(&d.folder).project;
        let settings = stores.load(&project);
        // An archive command wants to see every worktree.
        if settings.script("archive") == Script::None {
            let state = store.state();
            let choice = remove::Choice {
                delete_branch: true,
                ..Default::default()
            };
            let steps = remove::Progress::default();
            if let Ok(report) = remove::look(Path::new(folder), Some(&project), &settings, state)
                && report.losses(true).is_empty()
            {
                let _ = remove::run(&report, &choice, &settings, state, &steps);
            }
        }
        // One that was cut off here is looked at again.
        if progress.cancel.load(Relaxed) {
            return;
        }
        let _ = store.update(&d.name, run.id, |r| r.tidy = true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_decides_and_one_that_cannot_run_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let settings = Stores::at(temp.path()).load(temp.path());
        let check =
            |text: &str, limit| needed(text, temp.path(), &settings, limit, &Progress::default());
        let long = Duration::from_secs(20);
        assert_eq!(check("test -d .", long), Ok(true));
        assert_eq!(check("exit 1", long), Ok(false));
        assert!(
            check("no-such-program-here", long)
                .unwrap_err()
                .contains("not found")
        );
        assert!(check("kill -9 $$", long).unwrap_err().contains("signal 9"));
        let start = Instant::now();
        assert!(check("sleep 30 & wait", Duration::from_millis(50)).is_err());
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    /// An automation whose worktree never gets ready, and its claimed run.
    fn stuck(temp: &Path, limit: Duration) -> (Store, Stores, Claim) {
        use crate::testing::git;
        let repo = temp.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(
            &repo,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@example.org",
                "commit",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        let hook = repo.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // It does not listen, and neither does what it started.
        let text = "#!/bin/sh\ntrap '' TERM\necho $$ > \"$SLC_TEST_PID\"\nsleep 600\n";
        let pid = temp.join("pid");
        std::fs::write(&hook, text.replace("$SLC_TEST_PID", pid.to_str().unwrap())).unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let store = Store::at(temp);
        let changes = vec![
            ("folder", Some(repo.to_str().unwrap().into())),
            (
                "command",
                Some(toml_edit::Array::from_iter(["true"]).into()),
            ),
            ("worktree", Some("new".into())),
            ("every", Some("1h".into())),
        ];
        let d = store.create("n", changes, &|_| Ok(())).unwrap();
        let mut claim = Claim::by_hand(&store, &d, Timestamp::now()).unwrap();
        claim.limit = limit;
        (store, Stores::at(temp), claim)
    }

    /// Waits for the hook to be gone. It was killed, but is there until it
    /// has run once more and the system has reaped it.
    fn hook_goes(temp: &Path) {
        let pid = std::fs::read_to_string(temp.join("pid")).unwrap();
        let pid = pid.trim().parse().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        // SAFETY: signal 0 only asks whether the process is there.
        while unsafe { nix::libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < end, "the hook goes on");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_preparation_that_hangs_ends_at_its_limit() {
        let temp = tempfile::tempdir().unwrap();
        let temp = temp.path().canonicalize().unwrap();
        let (store, stores, claim) = stuck(&temp, Duration::from_secs(3));
        assert!(claim.start(&stores).is_err());
        let run = store.runs("n").unwrap().pop().unwrap();
        assert_eq!(run.outcome, Outcome::Failed);
        assert!(run.note.contains("took over"), "{}", run.note);
        assert!(run.worktree && run.session.is_none());
        hook_goes(&temp);
    }

    #[test]
    fn stopping_a_preparation_ends_what_it_waits_for() {
        let temp = tempfile::tempdir().unwrap();
        let temp = temp.path().canonicalize().unwrap();
        let (store, stores, claim) = stuck(&temp, PREPARATION);
        let work = thread::spawn(move || claim.start(&stores));
        let end = Instant::now() + Duration::from_secs(30);
        while !std::fs::read_to_string(temp.join("pid")).is_ok_and(|t| t.ends_with('\n')) {
            assert!(Instant::now() < end && !work.is_finished());
            thread::sleep(Duration::from_millis(5));
        }
        let run = store.runs("n").unwrap().pop().unwrap();
        stop(&store, "n", &run).unwrap();
        assert!(work.join().unwrap().is_err());
        let run = store.runs("n").unwrap().pop().unwrap();
        assert_eq!(run.outcome, Outcome::Stopped);
        hook_goes(&temp);
    }
}
