use super::{
    About, Action, Answer, DEADLINE, Owned, PLACE, Reply, Request, Start, Wait,
    driver::{Browser, Report},
    receive, reply, send, socket_dir,
    users::{Turns, Users},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env, fs,
    io::{self, Read},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use subline_core::{Run, Store, random_key, tab_origin};

pub(super) fn start(start: &Start) -> Result<Answer> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_read_timeout(Some(DEADLINE))?;
    parent.set_write_timeout(Some(DEADLINE))?;
    child.set_read_timeout(Some(DEADLINE))?;
    let mut cmd = Command::new(env::current_exe()?);
    cmd.arg("__tab_owner")
        // Outlives the caller, so it must not hold on to a folder of theirs.
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(child.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(child)))
        .stderr(Stdio::null());
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"SUBLINE_") && name != "SUBLINE_CODE_BROWSER" {
            cmd.env_remove(name);
        }
    }
    // SAFETY: setsid is async-signal-safe and uses no shared memory. Leave the worker PTY.
    unsafe {
        cmd.pre_exec(|| {
            if nix::libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let _child = cmd.spawn()?;
    drop(cmd);
    send(&parent, start)?;
    let result = reply(&parent).context("could not start private browser")?;
    // Confirm receipt. On timeout the owner sees EOF and drops its browser.
    send(&parent, &true)?;
    Ok(result)
}

const TAKEN: &str = "this browser is already running";

/// Whether another owner holds the place, perhaps only until it has ended.
pub(super) fn is_taken(e: &anyhow::Error) -> bool {
    e.chain().any(|e| e.to_string().contains(TAKEN))
}

struct SocketDir(PathBuf, fs::File);

impl SocketDir {
    fn claim(path: PathBuf) -> Result<Self> {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
        Self::take(path)
    }

    /// Hold the folder that is there and empty it.
    fn take(path: PathBuf) -> Result<Self> {
        let lock = fs::File::options()
            .read(true)
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
            .open(&path)?;
        super::private(lock.metadata()?)?;
        lock.try_lock().context(TAKEN)?;
        // The one before removes its folder and then lets go of it.
        let held = lock.metadata()?;
        ensure!(
            path.symlink_metadata()
                .is_ok_and(|now| (now.dev(), now.ino()) == (held.dev(), held.ino())),
            TAKEN
        );
        // Only an interrupted owner can leave these behind without holding the lock.
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            if name == "control" && kind.is_socket() {
                fs::remove_file(entry.path())?;
            } else if name.as_encoded_bytes().starts_with(b"slc-browser-") && kind.is_dir() {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(Self(path, lock))
    }
}

/// Remove what owners left that were killed, with the cookies of their pages.
/// One that runs holds its folder.
fn sweep(place: &Path) {
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"slc-tab-")
        {
            drop(SocketDir::take(entry.path()));
        }
    }
}

impl Drop for SocketDir {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("control"));
        let _ = fs::remove_dir(&self.0);
        let _ = self.1.unlock();
    }
}

struct Owner {
    start: Start,
    instance: String,
    tab: Browser,
    users: Users,
    turns: Turns,
    used: Instant,
    socket: UnixListener,
    _dir: SocketDir,
}

impl Start {
    fn run(&self, id: i64) -> Result<Run> {
        self.find(id, Store::patient_reader(&self.dir)?)
    }

    fn find(&self, id: i64, db: Option<Store>) -> Result<Run> {
        let db = db.context("task database missing")?;
        let task = db.task_for_run(id)?;
        task.runs
            .into_iter()
            .next()
            .filter(|r| r.id == id && r.observation_key.as_ref() == Some(&self.key))
            .context("worker replaced")
    }

    fn wanted(&self) -> Result<()> {
        if let Owned::Run { id } = self.owned {
            ensure!(self.run(id)?.state == "running", "worker no longer active");
        }
        Ok(())
    }
}

fn said(text: String) -> Answer {
    Answer {
        said: text,
        ..Answer::default()
    }
}

fn picture(bytes: Vec<u8>) -> Answer {
    Answer {
        data: Some(STANDARD.encode(bytes)),
        ..Answer::default()
    }
}

fn report(report: Report) -> Answer {
    Answer {
        said: report.said,
        page: report.page,
        ..Answer::default()
    }
}

/// Follows a run through review, for the browser of a worker.
struct Watch {
    last_read: Instant,
    supervisor_seen: bool,
}

impl Owner {
    fn launch(start: Start) -> Result<Self> {
        start.wanted()?;
        let dir = SocketDir::claim(socket_dir(&start.key)?)?;
        let socket = UnixListener::bind(dir.0.join("control"))?;
        socket.set_nonblocking(true)?;
        let instance = random_key()?;
        let tab = Browser::launch(&start.url, &dir.0, start.headless, start.local_only)?;
        start.wanted()?;
        let mut users = Users::default();
        users.add(start.user.clone());
        let mut turns = Turns::default();
        turns.took(start.user.clone(), tab.position());
        Ok(Self {
            start,
            instance,
            tab,
            users,
            turns,
            used: Instant::now(),
            socket,
            _dir: dir,
        })
    }

    fn about(&mut self) -> About {
        self.users.any();
        let (url, title, tabs) = self.tab.summary();
        About {
            dir: self.start.dir.clone(),
            owned: self.start.owned.clone(),
            url,
            title,
            tabs,
            headless: self.tab.headless(),
            users: self.users.names(),
            unused: self.used.elapsed(),
        }
    }

    fn review(&mut self, run: &Run, instance: &str, capture: bool) -> Result<Answer> {
        ensure!(
            run.state == "review"
                && instance == self.instance
                && run.tab.as_deref() == Some(instance),
            "review no longer current"
        );
        let url = self.tab.url()?;
        ensure!(
            run.preview.as_deref() == Some(tab_origin(&url)?.as_str()),
            "the original tab has left the submitted origin"
        );
        if capture {
            let image = self.tab.screenshot(None, false)?;
            ensure!(
                tab_origin(&self.tab.url()?)? == tab_origin(&url)?,
                "tab changed servers"
            );
            return Ok(picture(image));
        }
        self.tab.show()?;
        Ok(Answer::default())
    }

    fn handle(&mut self, request: Request) -> Result<Answer> {
        let Request {
            action,
            user,
            local_only,
        } = request;
        self.tab.restrict(self.start.local_only || local_only);
        // Looking changes nothing, neither the page nor how long it stays.
        match action {
            Action::Describe => {
                return Ok(Answer {
                    about: Some(self.about()),
                    ..Answer::default()
                });
            }
            Action::Show if self.tab.headless() => {
                return Ok(picture(self.tab.screenshot(None, false)?));
            }
            Action::Show => {
                self.tab.show()?;
                return Ok(said("The browser window is in front".into()));
            }
            _ => (),
        }
        match self.start.owned {
            Owned::Run { id } => {
                let run = self.start.run(id)?;
                if let Action::Review { instance, capture } = action {
                    return self.review(&run, &instance, capture);
                }
                ensure!(
                    !matches!(action, Action::End { .. }),
                    "this browser belongs to worker R{id}. It ends when the run is accepted or stopped"
                );
                ensure!(run.state == "running", "browser input ends at submission");
            }
            Owned::Worktree { .. } => {
                ensure!(
                    !matches!(action, Action::Submit | Action::Review { .. }),
                    "only a worker hands off its tab"
                );
                if let Action::Close { force } | Action::End { force } = action {
                    self.users.remove(user.as_ref());
                    let rest = self.users.any();
                    return Ok(Answer {
                        done: force || !rest,
                        said: if rest && !force {
                            format!(
                                "The browser stays open for {}. End it for everyone with slc browser close --force",
                                self.users.names().join(", ")
                            )
                        } else {
                            "The browser has ended and its profile is gone".into()
                        },
                        ..Answer::default()
                    });
                }
                self.users.add(user.clone());
            }
        }
        self.used = Instant::now();
        self.tab.listen()?;
        if action.acts()
            && let Some(other) = self.turns.moved(user.as_ref(), &self.tab.position())
        {
            bail!(
                "this browser shows another page than after your last command, and {other} used it since. Nothing was done. Take a new snapshot, or use a tab of your own with slc browser tab new URL"
            );
        }
        let result = self.perform(action);
        self.turns.took(user, self.tab.position());
        result
    }

    fn perform(&mut self, action: Action) -> Result<Answer> {
        let tab = &mut self.tab;
        Ok(match action {
            Action::Submit => {
                let url = tab.url()?;
                said(serde_json::to_string(&(tab_origin(&url)?, &self.instance))?)
            }
            // A worker's own browser ends at its word.
            Action::Close { .. } => Answer {
                done: true,
                ..Answer::default()
            },
            Action::Open(url) => said(tab.open(&url)?),
            Action::Url => said(tab.url()?),
            Action::Snapshot {
                part,
                interactive,
                depth,
                addresses,
            } => report(tab.snapshot(part.as_deref(), interactive, depth, addresses)?),
            Action::Look(look) => report(tab.look(&look)?),
            Action::Click {
                target,
                button,
                times,
            } => said(tab.click(&target, &button, times)?),
            Action::Hover(target) => said(tab.hover(&target)?),
            Action::Fill(target, text) => said(tab.fill(&target, &text)?),
            Action::Type(target, text) => said(tab.type_text(target.as_deref(), &text)?),
            Action::Press(key, target) => said(tab.press(&key, target.as_deref())?),
            Action::Select(target, options) => said(tab.select(&target, &options)?),
            Action::Check(target, on) => said(tab.check(&target, on)?),
            Action::Upload(target, files) => said(tab.upload(&target, &files)?),
            Action::Drag(from, to) => said(tab.drag(&from, &to)?),
            Action::Scroll(target, by) => said(tab.scroll(target.as_deref(), by)?),
            Action::Wait(wait) => {
                let (done, state) = self.wait(&wait)?;
                Answer {
                    done,
                    said: state,
                    ..Answer::default()
                }
            }
            Action::Travel(by) => said(tab.travel(by)?),
            Action::Tabs => {
                tab.titles();
                said(tab.tabs())
            }
            Action::Tab(number) => said(tab.switch(number)?),
            Action::NewTab(url) => said(tab.new_tab(&url)?),
            Action::CloseTab(number) => said(tab.close_tab(number)?),
            Action::Dialog(answer) => said(tab.dialog(answer)?),
            Action::Viewport(view) => said(tab.viewport(view)?),
            Action::Capture { target, full } => picture(tab.screenshot(target.as_deref(), full)?),
            Action::Console {
                errors,
                after,
                limit,
                clear,
            } => Answer {
                log: Some(tab.console(errors, after, limit, clear)?),
                ..Answer::default()
            },
            Action::Network {
                failed,
                after,
                limit,
                clear,
            } => Answer {
                log: Some(tab.network(failed, after, limit, clear)?),
                ..Answer::default()
            },
            Action::Request(number, credentials) => report(tab.request(number, credentials)?),
            Action::Body(number) => picture(tab.body(number)?),
            Action::Review { .. } | Action::Describe | Action::Show | Action::End { .. } => {
                bail!("not an action on a page")
            }
        })
    }

    fn wait(&mut self, wait: &Wait) -> Result<(bool, String)> {
        self.tab.reached(wait)
    }

    fn accept(&mut self, mut stream: UnixStream) -> Result<bool> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let request: Request = receive(&stream, 1 << 20)?;
        let submit = matches!(request.action, Action::Submit);
        let close = matches!(request.action, Action::Close { .. } | Action::End { .. });
        let result = self.handle(request).map_err(|e| format!("{e:#}"));
        send(&stream, &result)?;
        if submit && result.is_ok() {
            // Hold this place in the queue until the submitter commits or disconnects.
            stream.set_read_timeout(Some(DEADLINE))?;
            let _ = stream.read(&mut [0]);
        }
        Ok(close && result.is_ok_and(|a| a.done))
    }

    /// Whether the browser still has someone to work for.
    fn needed(&mut self, watch: &mut Watch) -> bool {
        use crate::tasks::process::{self, Status};
        let id = match &self.start.owned {
            Owned::Run { id } => *id,
            Owned::Worktree { root, idle } => {
                return self.tab.alive()
                    && self.users.any()
                    && self.used.elapsed() < *idle
                    && root.is_dir();
            }
        };
        let supervisor = process::status(&self.start.dir, &self.start.key);
        watch.supervisor_seen |= supervisor == Status::Observing;
        // This looks again soon, and a command may be waiting meanwhile.
        match Store::reader(&self.start.dir).and_then(|db| self.start.find(id, db)) {
            Ok(r)
                if r.state == "running"
                    && watch.supervisor_seen
                    && supervisor != Status::Observing =>
            {
                false
            }
            Ok(r) if r.state == "running" => {
                watch.last_read = Instant::now();
                self.tab.alive()
            }
            // The lead was promised this tab and no other.
            Ok(r) if r.state == "review" && r.tab.as_ref() == Some(&self.instance) => {
                watch.last_read = Instant::now();
                self.tab.tab_open()
            }
            Ok(_) => false,
            Err(_) => watch.last_read.elapsed() < Duration::from_secs(5) && self.tab.alive(),
        }
    }

    fn run(&mut self) -> Result<()> {
        let mut next_check = Instant::now();
        let mut watch = Watch {
            last_read: Instant::now(),
            supervisor_seen: false,
        };
        let pace = Duration::from_millis(match self.start.owned {
            Owned::Run { .. } => 500,
            Owned::Worktree { .. } => 2000,
        });
        loop {
            if Instant::now() >= next_check {
                if !self.needed(&mut watch) {
                    break;
                }
                next_check = Instant::now() + pace;
            }
            let left = next_check.saturating_duration_since(Instant::now());
            // Events must leave the pipe, or a busy page fills it and stops.
            if self.sleep(left)? && self.tab.listen().is_err() {
                break;
            }
            match self.socket.accept() {
                Ok((stream, _)) => {
                    if self.accept(stream).unwrap_or(false) {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.into()),
            }
        }
        // Nobody should queue here while the browser shuts down.
        let _ = fs::remove_file(self._dir.0.join("control"));
        Ok(())
    }

    /// Until a command or an event arrives. True for an event.
    fn sleep(&self, time: Duration) -> Result<bool> {
        let wait = |fd| nix::libc::pollfd {
            fd,
            events: nix::libc::POLLIN,
            revents: 0,
        };
        let mut fds = [wait(self.socket.as_raw_fd()), wait(self.tab.events())];
        // SAFETY: both descriptors stay open and the array has two entries.
        let ready = unsafe { nix::libc::poll(fds.as_mut_ptr(), 2, time.as_millis() as i32 + 1) };
        if ready < 0 {
            let e = io::Error::last_os_error();
            ensure!(e.kind() == io::ErrorKind::Interrupted, e);
        }
        Ok(ready > 0 && fds[1].revents != 0)
    }
}

pub(crate) fn serve() -> Result<()> {
    let start: Start = receive(io::stdin().lock(), 1 << 20)?;
    crate::logs::start_in(&start.dir);
    let mut owner = match Owner::launch(start) {
        Ok(owner) => owner,
        Err(e) => {
            send(io::stdout().lock(), &Reply::Err(format!("{e:#}")))?;
            bail!("browser launch failed")
        }
    };
    // A redirect can change the origin before the first worker action.
    let place = match owner.start.owned {
        Owned::Run { .. } => tab_origin(&owner.tab.summary().0)?,
        Owned::Worktree { .. } => owner.tab.place(true)?,
    };
    send(io::stdout().lock(), &Reply::Ok(said(place)))?;
    ensure!(receive::<bool>(io::stdin().lock(), 16)?, "launch cancelled");
    sweep(Path::new(PLACE));
    owner.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_abandoned_socket_can_be_reclaimed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("owner");
        let first = SocketDir::claim(path.clone())?;
        let socket = path.join("control");
        let listener = UnixListener::bind(&socket)?;
        assert!(SocketDir::claim(path.clone()).is_err());
        assert!(socket.exists());
        drop(listener);
        drop(first);
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        drop(UnixListener::bind(&socket)?);
        fs::create_dir(path.join("slc-browser-test"))?;
        let replacement = SocketDir::claim(path.clone())?;
        assert_eq!(fs::read_dir(&path)?.count(), 0);
        drop(replacement);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn what_a_killed_owner_left_goes_and_a_running_one_stays() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = |name: &str| tmp.path().join(name);
        let running = SocketDir::claim(path("slc-tab-running"))?;
        fs::create_dir(path("slc-tab-running/slc-browser-a"))?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path("slc-tab-killed"))?;
        fs::create_dir_all(path("slc-tab-killed/slc-browser-b/Default"))?;
        drop(UnixListener::bind(path("slc-tab-killed/control"))?);
        fs::create_dir(path("other"))?;
        std::os::unix::fs::symlink(path("other"), path("slc-tab-link"))?;
        sweep(tmp.path());
        assert!(path("slc-tab-running/slc-browser-a").exists());
        assert!(!path("slc-tab-killed").exists());
        assert!(path("other").exists() && path("slc-tab-link").exists());
        drop(running);
        Ok(())
    }
}
