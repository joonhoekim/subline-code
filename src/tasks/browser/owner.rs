use super::{Action, DEADLINE, Reply, Start, driver::Browser, receive, reply, send, socket_dir};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env, fs,
    io::{self, Read},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_core::{Run, Store, random_key, tab_origin};

pub(super) fn start(start: &Start) -> Result<String> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_read_timeout(Some(DEADLINE))?;
    parent.set_write_timeout(Some(DEADLINE))?;
    child.set_read_timeout(Some(DEADLINE))?;
    let mut cmd = Command::new(env::current_exe()?);
    cmd.arg("__tab_owner")
        .current_dir(&start.dir)
        .stdin(Stdio::from(OwnedFd::from(child.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(child)))
        .stderr(Stdio::null());
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"SUBLINE_")
            && name != "SUBLINE_CODE_BROWSER"
            && name != "SUBLINE_CODE_BROWSER_HEADLESS"
        {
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

struct SocketDir(PathBuf, fs::File);

impl SocketDir {
    fn claim(path: PathBuf) -> Result<Self> {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
        let lock = fs::File::options()
            .read(true)
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
            .open(&path)?;
        super::private(lock.metadata()?)?;
        lock.try_lock()
            .context("a tab already exists for this run")?;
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
    socket: UnixListener,
    _dir: SocketDir,
}

impl Start {
    fn current(&self) -> Result<Run> {
        let db = Store::reader(&self.dir)?.context("task database missing")?;
        let task = db.task_for_run(self.run)?;
        task.runs
            .into_iter()
            .next()
            .filter(|r| r.id == self.run && r.observation_key.as_ref() == Some(&self.registration))
            .context("worker replaced")
    }
}

impl Owner {
    fn launch(start: Start) -> Result<Self> {
        ensure!(
            start.current()?.state == "running",
            "worker no longer active"
        );
        let dir = SocketDir::claim(socket_dir(&start.registration)?)?;
        let socket = UnixListener::bind(dir.0.join("control"))?;
        socket.set_nonblocking(true)?;
        let instance = random_key()?;
        let tab = Browser::launch(&start.url, &dir.0, start.local_only)?;
        ensure!(
            start.current()?.state == "running",
            "worker no longer active"
        );
        Ok(Self {
            start,
            instance,
            tab,
            socket,
            _dir: dir,
        })
    }

    fn handle(&mut self, action: Action) -> Result<String> {
        let run = self.start.current()?;
        if let Action::Review { instance, capture } = action {
            ensure!(
                run.state == "review"
                    && instance == self.instance
                    && run.tab.as_ref() == Some(&instance),
                "review no longer current"
            );
            let url = self.tab.url()?;
            ensure!(
                run.preview.as_deref() == Some(tab_origin(&url)?.as_str()),
                "the original tab has left the submitted origin"
            );
            if capture {
                let image = self.tab.screenshot()?;
                ensure!(
                    tab_origin(&self.tab.url()?)? == tab_origin(&url)?,
                    "tab changed servers"
                );
                return Ok(STANDARD.encode(image));
            }
            self.tab.show()?;
            return Ok(String::new());
        }
        ensure!(run.state == "running", "browser input ends at submission");
        match action {
            Action::Submit => {
                let url = self.tab.url()?;
                return Ok(serde_json::to_string(&(tab_origin(&url)?, &self.instance))?);
            }
            Action::Url => return self.tab.url(),
            Action::Fill(selector, value) => self.tab.fill(&selector, &value)?,
            Action::Click(selector) => self.tab.click(&selector)?,
            Action::Capture => return Ok(STANDARD.encode(self.tab.screenshot()?)),
            Action::Close => (),
            Action::Review { .. } => unreachable!(),
        }
        Ok(String::new())
    }

    fn accept(&mut self, mut stream: UnixStream) -> Result<bool> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let action: Action = receive(&stream, 1 << 20)?;
        let submit = matches!(action, Action::Submit);
        let close = matches!(action, Action::Close);
        let result = self.handle(action).map_err(|e| format!("{e:#}"));
        send(&stream, &result)?;
        if submit && result.is_ok() {
            // Hold this place in the queue until the submitter commits or disconnects.
            stream.set_read_timeout(Some(DEADLINE))?;
            let _ = stream.read(&mut [0]);
        }
        Ok(close && result.is_ok())
    }

    fn run(&mut self) -> Result<()> {
        let mut next_check = Instant::now();
        let mut last_read = Instant::now();
        let mut missed = 0;
        let mut supervisor_seen = false;
        loop {
            if Instant::now() >= next_check {
                use crate::tasks::process::{self, Status};
                let supervisor = process::status(&self.start.dir, &self.start.registration);
                supervisor_seen |= supervisor == Status::Observing;
                match self.start.current() {
                    Ok(r)
                        if r.state == "running"
                            && supervisor_seen
                            && supervisor != Status::Observing =>
                    {
                        break;
                    }
                    Ok(r)
                        if r.state == "running"
                            || (r.state == "review" && r.tab.as_ref() == Some(&self.instance)) =>
                    {
                        last_read = Instant::now()
                    }
                    Ok(_) => break,
                    Err(_) if last_read.elapsed() < Duration::from_secs(5) => (),
                    Err(_) => break,
                }
                missed = if self.tab.alive() { 0 } else { missed + 1 };
                if missed >= 3 {
                    break;
                }
                next_check = Instant::now() + Duration::from_millis(500);
            }
            match self.socket.accept() {
                Ok((stream, _)) => {
                    if self.accept(stream).unwrap_or(false) {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50))
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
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
    let origin = tab_origin(&owner.tab.url()?)?;
    send(io::stdout().lock(), &Reply::Ok(origin))?;
    ensure!(receive::<bool>(io::stdin().lock(), 16)?, "launch cancelled");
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
}
