//! Managed browsers. Each has an owner process that outlives the command and
//! alone holds the private browser pipe. Commands reach it through a socket.
mod driver;
mod owner;
mod users;

use crate::sessions::clean;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
#[cfg(test)]
pub(crate) use driver::Line;
pub(crate) use driver::{Log, Look, View};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use subline_core::{Link, Report, Run, Store, Worker, browser_origin};
use users::User;

/// Who a browser belongs to decides who may use it and when it ends.
#[derive(Clone, Serialize, Deserialize)]
enum Owned {
    /// One assigned worker. The lead takes over what it submits.
    Run { id: i64 },
    /// Every session in a worktree. It ends with the last one, or unused.
    Worktree { root: PathBuf, idle: Duration },
}

#[derive(Serialize, Deserialize)]
struct Start {
    /// The state directory. Browsers of another one stay out of sight.
    dir: PathBuf,
    owned: Owned,
    /// Names the socket. A worker's is the registration of its run.
    key: String,
    url: String,
    local_only: bool,
    headless: bool,
    user: Option<User>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Wait {
    /// Text or an element that is there, or no longer is.
    Text(String, bool),
    Selector(String, bool),
    Url(String),
    Idle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Action {
    Open(String),
    Url,
    Snapshot {
        part: Option<String>,
        interactive: bool,
        depth: Option<usize>,
        addresses: bool,
    },
    Look(Look),
    Click {
        target: String,
        button: String,
        times: u32,
    },
    Hover(String),
    Fill(String, String),
    Type(Option<String>, String),
    Press(String, Option<String>),
    Select(String, Vec<String>),
    Check(String, bool),
    Upload(String, Vec<String>),
    Drag(String, String),
    Scroll(Option<String>, Option<(f64, f64)>),
    Wait(Wait),
    /// Back, forward, or the same page again.
    Travel(i64),
    Tabs,
    Tab(u64),
    NewTab(String),
    CloseTab(Option<u64>),
    Dialog(Option<(bool, Option<String>)>),
    Viewport(Option<View>),
    Capture {
        target: Option<String>,
        full: bool,
    },
    Console {
        errors: bool,
        after: u64,
        limit: usize,
        clear: bool,
    },
    Network {
        failed: bool,
        after: u64,
        limit: usize,
        clear: bool,
    },
    Request(u64, bool),
    Body(u64),
    Close {
        force: bool,
    },
    /// The same for a browser named by its ID, which may be a worker's.
    End {
        force: bool,
    },
    /// For the user: what runs, and what it shows.
    Describe,
    Show,
    Submit,
    Review {
        instance: String,
        capture: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct Request {
    action: Action,
    user: Option<User>,
    local_only: bool,
}

impl Action {
    /// Whether it changes the page that is there, whichever that is.
    fn acts(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::Hover(_)
                | Self::Fill(..)
                | Self::Type(..)
                | Self::Press(..)
                | Self::Select(..)
                | Self::Check(..)
                | Self::Upload(..)
                | Self::Drag(..)
                | Self::Scroll(..)
                | Self::Travel(_)
                | Self::CloseTab(None)
                | Self::Dialog(Some(_))
        )
    }
}

/// `said` is ours. `page` and `log` hold what the page wrote.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub said: String,
    pub page: Option<String>,
    pub log: Option<Log>,
    /// A picture or a body, in base64.
    data: Option<String>,
    /// Whether what `wait` asks for is there, or the browser ended.
    pub done: bool,
    about: Option<About>,
}

#[derive(Serialize, Deserialize)]
struct About {
    dir: PathBuf,
    owned: Owned,
    url: String,
    title: String,
    tabs: usize,
    headless: bool,
    users: Vec<String>,
    unused: Duration,
}

impl Answer {
    fn windowless(&self) -> bool {
        self.about.as_ref().is_some_and(|a| a.headless)
    }

    pub(crate) fn bytes(&self) -> Result<Vec<u8>> {
        Ok(STANDARD.decode(self.data.as_deref().context("missing browser data")?)?)
    }
}

type Reply = std::result::Result<Answer, String>;
/// Longer than any single action takes.
const DEADLINE: Duration = Duration::from_secs(40);

fn send(mut stream: impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}

fn receive<T: serde::de::DeserializeOwned>(mut stream: impl Read, limit: usize) -> Result<T> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!(size <= limit, "browser message too large");
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn reply(stream: &UnixStream) -> Result<Answer> {
    receive::<Reply>(stream, 64 << 20)?.map_err(anyhow::Error::msg)
}

/// Where the folders of all owners are.
const PLACE: &str = "/tmp";

fn socket_dir(registration: &str) -> Result<PathBuf> {
    ensure!(
        registration.len() == 64 && registration.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid registration"
    );
    Ok(Path::new(PLACE).join(format!("slc-tab-{registration}")))
}

fn private(meta: std::fs::Metadata) -> Result<()> {
    // SAFETY: geteuid takes no arguments and only reads the process identity.
    let uid = unsafe { nix::libc::geteuid() };
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == uid,
        "invalid tab owner"
    );
    Ok(())
}

fn connect(registration: &str) -> Result<UnixStream> {
    let dir = socket_dir(registration)?;
    private(dir.symlink_metadata()?)?;
    let stream = UnixStream::connect(dir.join("control"))?;
    stream.set_read_timeout(Some(DEADLINE))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    Ok(stream)
}

fn request(key: &str, request: &Request) -> Result<(Answer, UnixStream)> {
    let stream = connect(key)?;
    send(&stream, request)?;
    let answer = reply(&stream).map_err(|e| match e.downcast_ref::<std::io::Error>() {
        Some(e) if ended(e) => anyhow::anyhow!("the browser has ended"),
        Some(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            anyhow::anyhow!("the browser is busy and did not answer. Try again")
        }
        _ => e,
    })?;
    if answer.done && matches!(request.action, Action::Close { .. } | Action::End { .. }) {
        // The profile goes last. Afterwards a new browser can start at once.
        let dir = socket_dir(key)?;
        let patience = Instant::now() + Duration::from_secs(5);
        while dir.symlink_metadata().is_ok() && Instant::now() < patience {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok((answer, stream))
}

fn ended(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
    )
}

/// Never replaces a file.
pub(crate) fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => {
                anyhow::anyhow!("{} exists. Choose another name", path.display())
            }
            _ => anyhow::anyhow!("cannot write {}: {e}", path.display()),
        })?;
    file.write_all(bytes)?;
    Ok(())
}

fn save_png(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "invalid browser image"
    );
    save(path, bytes)
}

fn current(db: &Store, worker: &Worker<'_>) -> Result<Run> {
    db.context(worker)?
        .runs
        .into_iter()
        .next()
        .filter(|r| r.id == worker.run)
        .context("run replaced")
}

/// The browser a command acts on.
pub(crate) struct Client {
    dir: PathBuf,
    owned: Owned,
    key: String,
    user: Option<User>,
    local_only: bool,
}

const IDLE: &str = "SUBLINE_CODE_BROWSER_IDLE_MINUTES";

/// Bytes of a path are not always text. Its fingerprint always is.
fn worktree_key(dir: &Path, root: &Path) -> String {
    let mut name = b"worktree\0".to_vec();
    name.extend(dir.as_os_str().as_encoded_bytes());
    name.push(0);
    name.extend(root.as_os_str().as_encoded_bytes());
    subline_core::fingerprint(&name)
}

impl Client {
    /// The browser of an assigned worker, until it submits.
    pub(crate) fn worker(dir: &Path, binding: &crate::tasks::Binding) -> Result<Self> {
        let db = Store::patient_reader(dir)?.context("task database unavailable")?;
        let run = current(&db, &binding.worker())?;
        ensure!(run.state == "running", "browser input ends at submission");
        Ok(Self {
            dir: dir.into(),
            owned: Owned::Run { id: run.id },
            key: run.observation_key.context("missing registration")?,
            user: None,
            local_only: binding.local_only,
        })
    }

    /// The browser that the sessions of a worktree share.
    pub(crate) fn worktree(dir: &Path, root: &Path) -> Result<Self> {
        let idle = match std::env::var(IDLE) {
            Ok(minutes) => minutes
                .parse()
                .ok()
                .filter(|m| (1..=7 * 24 * 60).contains(m))
                .with_context(|| format!("{IDLE} must be a number of minutes, up to a week"))?,
            Err(_) => 60,
        };
        Ok(Self {
            key: worktree_key(dir, root),
            dir: dir.into(),
            owned: Owned::Worktree {
                root: root.into(),
                idle: Duration::from_secs(idle * 60),
            },
            user: User::current(),
            local_only: crate::launch::local_only(),
        })
    }

    pub(crate) fn is_worker(&self) -> bool {
        matches!(self.owned, Owned::Run { .. })
    }

    pub(crate) fn ask(&self, action: Action) -> Result<Answer> {
        ensure!(
            connect(&self.key).is_ok(),
            "no browser is open {}. Start with slc browser open URL",
            if self.is_worker() {
                "for this run"
            } else {
                "for this worktree"
            }
        );
        self.send(action)
    }

    fn send(&self, action: Action) -> Result<Answer> {
        let request = Request {
            action,
            user: self.user.clone(),
            local_only: self.local_only,
        };
        Ok(self::request(&self.key, &request)?.0)
    }

    /// Start the browser, or load the address in the one that runs.
    /// `window` asks for one the user can see.
    pub(crate) fn open(&self, url: &str, window: bool) -> Result<Answer> {
        browser_origin(url, self.local_only)?;
        let set = std::env::var_os("SUBLINE_CODE_BROWSER_HEADLESS").is_some_and(|v| v == "1");
        let start = Start {
            dir: self.dir.clone(),
            owned: self.owned.clone(),
            key: self.key.clone(),
            url: url.into(),
            local_only: self.local_only,
            // A lead looks at a worker's tab. Windows of a shared browser would
            // appear in front of the user's work without being asked for.
            headless: !window && (set || !self.is_worker()),
            user: self.user.clone(),
        };
        let patience = Instant::now() + Duration::from_secs(5);
        loop {
            let (running, result) = match connect(&self.key) {
                Ok(_) => (true, self.send(Action::Open(url.into()))),
                Err(_) => (false, owner::start(&start)),
            };
            match result {
                Ok(mut answer) => {
                    if running && window && self.send(Action::Describe)?.windowless() {
                        answer.said +=
                            "\nThis browser already ran. For a window, close it and open again";
                    }
                    return Ok(answer);
                }
                // One that is ending makes room, and another session can start
                // one at the same moment.
                Err(e)
                    if Instant::now() < patience
                        && (owner::is_taken(&e) || running && connect(&self.key).is_err()) =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) fn capture(&self, path: &Path, target: Option<String>, full: bool) -> Result<()> {
        // Say so before taking a picture that cannot be kept.
        ensure!(
            path.symlink_metadata().is_err(),
            "{} exists. Choose another name",
            path.display()
        );
        save_png(path, &self.ask(Action::Capture { target, full })?.bytes()?)
    }
}

/// A browser that runs, found by its socket.
pub(crate) struct Running {
    key: String,
    about: About,
}

impl Running {
    pub(crate) fn id(&self) -> &str {
        &self.key[..6]
    }

    pub(crate) fn is(&self, client: &Client) -> bool {
        self.key == client.key
    }

    pub(crate) fn describe(&self) -> String {
        let minutes = self.about.unused.as_secs() / 60;
        let (place, users) = match &self.about.owned {
            Owned::Run { id } => (
                format!("worker R{id}"),
                "ends when the run is accepted or stopped".to_owned(),
            ),
            Owned::Worktree { root, idle } => (
                clean(&root.to_string_lossy()),
                format!(
                    "used by {}, last {minutes} min ago, ends after {} min unused",
                    self.about.users.join(", "),
                    idle.as_secs() / 60
                ),
            ),
        };
        format!(
            "{}  {place}\n        {} {}\n        {}{}, {users}",
            self.id(),
            driver::quote(&self.about.url),
            driver::quote(&self.about.title),
            if self.about.headless {
                "no window"
            } else {
                "window"
            },
            match self.about.tabs {
                1 => String::new(),
                n => format!(", {n} tabs"),
            },
        )
    }

    pub(crate) fn send(&self, client: &Client, action: Action) -> Result<Answer> {
        let request = Request {
            action,
            user: client.user.clone(),
            local_only: client.local_only,
        };
        Ok(self::request(&self.key, &request)?.0)
    }
}

/// Every managed browser of this user and state directory.
pub(crate) fn running(dir: &Path) -> Result<Vec<Running>> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(PLACE)? {
        let name = entry?.file_name();
        let Some(key) = name.to_str().and_then(|n| n.strip_prefix("slc-tab-")) else {
            continue;
        };
        let request = Request {
            action: Action::Describe,
            user: None,
            local_only: false,
        };
        // Someone else's, or one that has just ended.
        if let Ok((answer, _)) = self::request(key, &request)
            && let Some(about) = answer.about.filter(|a| a.dir == dir)
        {
            all.push(Running {
                key: key.to_owned(),
                about,
            });
        }
    }
    all.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(all)
}

pub(crate) fn finish(
    db: &mut Store,
    worker: &Worker<'_>,
    report: &Report<'_>,
    key: &str,
) -> Result<i64> {
    let run = current(db, worker)?;
    // A committed receipt can be replayed even if the reviewer has since closed the tab.
    if let (Some(url), Some(instance)) = (run.preview, run.tab) {
        let link = Link::Tab(&url, &instance);
        return db.report(worker, &Report { link, ..*report }, key);
    }
    ensure!(run.state == "running", "run no longer active");
    // The owner processes no other command until this connection closes.
    let submit = Request {
        action: Action::Submit,
        user: None,
        local_only: false,
    };
    let socket = run.observation_key.context("missing registration")?;
    let (answer, guard) = request(&socket, &submit).context("original browser tab unavailable")?;
    let (url, instance): (String, String) = serde_json::from_str(&answer.said)?;
    let link = Link::Tab(&url, &instance);
    let submitted = db.report(worker, &Report { link, ..*report }, key);
    drop(guard);
    submitted
}

pub(crate) fn review(db: &Store, id: i64, instance: &str, screenshot: Option<&str>) -> Result<()> {
    let task = db.task_for_run(id)?;
    let run = task
        .runs
        .into_iter()
        .next()
        .filter(|r| r.id == id && r.state == "review" && r.tab.as_deref() == Some(instance))
        .context("review no longer current")?;
    let review = Request {
        action: Action::Review {
            instance: instance.to_owned(),
            capture: screenshot.is_some(),
        },
        user: None,
        local_only: false,
    };
    let key = run.observation_key.context("missing registration")?;
    let (answer, _) = request(&key, &review).context("original browser tab unavailable")?;
    if let Some(path) = screenshot {
        save_png(Path::new(path), &answer.bytes()?)?;
    }
    Ok(())
}

pub(crate) use owner::serve;
