//! The files of a worktree and the search over them, both away from the input
//! thread. One thread lists files, a second scores them and publishes what it
//! has, so the list is useful before it is complete.
use super::target::Target;
use crate::{files::Place, sessions::clean, widgets::Query};
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read},
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

/// More rows than anyone scrolls through. A longer query brings up the rest.
const SHOWN: usize = 1000;
/// Keeps the memory of a folder full of generated files in bounds.
const FILES: usize = 500_000;
const NAME: u64 = 16 * 1024;
const CHUNK: usize = 8192;

pub struct Row {
    /// Relative to the worktree.
    pub path: PathBuf,
    pub text: String,
}

#[derive(Default)]
pub struct Found {
    /// The number of the query it answers.
    pub query: u64,
    pub rows: Vec<Arc<Row>>,
    pub matches: usize,
    pub files: usize,
    pub listing: bool,
    pub more: bool,
    pub place: Option<Place>,
    pub error: Option<String>,
}

enum Message {
    Files(Vec<Row>),
    Listed(Result<bool, String>),
    Query(u64, String),
}

#[derive(Default)]
struct Shared {
    found: Mutex<Option<Found>>,
    child: Mutex<Process>,
}

#[derive(Default)]
struct Process {
    stopped: bool,
    child: Option<Child>,
}

/// Dropping it ends both threads and the program that lists the files.
pub struct Index {
    send: Sender<Message>,
    shared: Arc<Shared>,
}

impl Index {
    /// `recent` files come first, the latest at the front.
    pub fn start(root: PathBuf, recent: Vec<PathBuf>, ignored: bool) -> Self {
        Self::with(root, recent, ignored, "rg")
    }

    fn with(root: PathBuf, recent: Vec<PathBuf>, ignored: bool, rg: &'static str) -> Self {
        let (send, messages) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let (lister, state, dir) = (send.clone(), shared.clone(), root.clone());
        thread::spawn(move || {
            let result = list(&dir, ignored, rg, &state, &lister);
            let _ = lister.send(Message::Listed(
                result.map_err(|e| clean(&format!("Cannot list files · {e}"))),
            ));
        });
        let state = Arc::downgrade(&shared);
        thread::spawn(move || {
            let mut matcher = Matcher::new(root, recent);
            while let Some(found) = matcher.next(&messages) {
                let Some(shared) = state.upgrade() else { break };
                *shared.found.lock().unwrap() = Some(found);
            }
        });
        Self { send, shared }
    }

    pub fn search(&self, number: u64, text: &str) {
        let _ = self.send.send(Message::Query(number, text.into()));
    }

    /// The newest result, once.
    pub fn take(&self) -> Option<Found> {
        self.shared.found.lock().unwrap().take()
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        let mut process = self.shared.child.lock().unwrap();
        process.stopped = true;
        if let Some(child) = &mut process.child {
            let _ = child.kill();
        }
    }
}

fn programs(root: &Path, ignored: bool, rg: &str) -> [Command; 2] {
    let mut ripgrep = Command::new(rg);
    ripgrep.args(["--no-config", "--files", "--null", "--hidden"]);
    ripgrep.args(["--no-require-git", "--no-messages", "--glob=!.git"]);
    if ignored {
        ripgrep.arg("--no-ignore");
    }
    let mut git = Command::new("git");
    git.args(["-c", "core.fsmonitor=false", "ls-files", "-z"]);
    git.args(["--cached", "--others", "--deduplicate"]);
    if !ignored {
        git.arg("--exclude-standard");
    }
    for command in [&mut ripgrep, &mut git] {
        command
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
    }
    [ripgrep, git]
}

/// True when the limit cut the list short.
fn list(
    root: &Path,
    ignored: bool,
    rg: &str,
    shared: &Shared,
    send: &Sender<Message>,
) -> io::Result<bool> {
    let mut output = None;
    for mut command in programs(root, ignored, rg) {
        let mut process = shared.child.lock().unwrap();
        if process.stopped {
            return Ok(false);
        }
        match command.spawn() {
            Ok(mut child) => {
                output = child.stdout.take();
                process.child = Some(child);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let output = output.ok_or_else(|| io::Error::other("Install ripgrep or Git"))?;
    let mut output = BufReader::with_capacity(64 * 1024, output);
    let (mut batch, mut count, mut more) = (vec![], 0, false);
    let mut sent = Instant::now();
    loop {
        let mut name = vec![];
        let read = output.by_ref().take(NAME).read_until(0, &mut name)?;
        if read == 0 {
            break;
        }
        if name.pop() != Some(0) {
            return Err(io::Error::other("Unexpected file name"));
        }
        if count == FILES {
            more = true;
            break;
        }
        count += 1;
        let path = PathBuf::from(OsStr::from_bytes(&name));
        let text = clean(&path.to_string_lossy());
        batch.push(Row { path, text });
        if batch.len() == CHUNK || sent.elapsed() > Duration::from_millis(100) {
            if send
                .send(Message::Files(std::mem::take(&mut batch)))
                .is_err()
            {
                break;
            }
            sent = Instant::now();
        }
    }
    let _ = send.send(Message::Files(batch));
    let child = shared.child.lock().unwrap().child.take();
    let Some(mut child) = child else {
        return Ok(more);
    };
    if more {
        let _ = child.kill();
    }
    let status = child.wait()?;
    // 1 means no files. 2 can mean that one folder could not be read.
    if count == 0 && !more && !matches!(status.code(), Some(0 | 1) | None) {
        return Err(io::Error::other(format!("the file list failed ({status})")));
    }
    Ok(more)
}

struct Matcher {
    root: PathBuf,
    recent: HashMap<PathBuf, i64>,
    rows: Vec<Arc<Row>>,
    number: u64,
    text: String,
    /// Matches among the first `seen` rows, as (order, length, row).
    scored: Vec<(i64, usize, usize)>,
    seen: usize,
    listing: bool,
    more: bool,
    error: Option<String>,
}

impl Matcher {
    fn new(root: PathBuf, recent: Vec<PathBuf>) -> Self {
        let count = recent.len() as i64;
        let recent = recent.into_iter().enumerate();
        Self {
            recent: recent.map(|(i, path)| (path, count - i as i64)).collect(),
            root,
            rows: vec![],
            number: 0,
            text: String::new(),
            scored: vec![],
            seen: 0,
            listing: true,
            more: false,
            error: None,
        }
    }

    fn accept(&mut self, message: Message) {
        match message {
            Message::Files(rows) => self.rows.extend(rows.into_iter().map(Arc::new)),
            Message::Listed(result) => {
                self.listing = false;
                match result {
                    Ok(more) => self.more = more,
                    Err(error) => self.error = Some(error),
                }
            }
            Message::Query(number, text) => {
                self.number = number;
                self.text = text;
                self.scored.clear();
                self.seen = 0;
            }
        }
    }

    /// Wait for something new and answer it. None ends the thread.
    fn next(&mut self, messages: &Receiver<Message>) -> Option<Found> {
        self.accept(messages.recv().ok()?);
        loop {
            // A newer query makes the rest of this one useless.
            loop {
                match messages.try_recv() {
                    Ok(message) => self.accept(message),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return None,
                }
            }
            let target = Target::parse(&self.text);
            let (path, error) = self.relative(&target.path);
            let query = Query::new(&path);
            let end = (self.seen + CHUNK).min(self.rows.len());
            for (i, row) in self.rows[self.seen..end].iter().enumerate() {
                if let Some(score) = query.score(&row.text, None) {
                    let recent = self.recent.get(&row.path).copied().unwrap_or(0);
                    let (score, length) = if query.is_empty() {
                        (recent, 0)
                    } else {
                        (score + if recent > 0 { 12 } else { 0 }, row.text.len())
                    };
                    self.scored.push((-score, length, self.seen + i));
                }
            }
            self.seen = end;
            if end == self.rows.len() {
                return Some(self.publish(target, &path, error));
            }
        }
    }

    /// An absolute path inside the worktree is searched by its relative part.
    fn relative(&self, path: &str) -> (String, Option<String>) {
        let given = Path::new(path);
        if !given.is_absolute() {
            return (path.strip_prefix("./").unwrap_or(path).into(), None);
        }
        let inside = |p: &Path| {
            let rest = p.strip_prefix(&self.root).ok()?;
            Some(rest.to_string_lossy().into_owned())
        };
        let real = || inside(&given.canonicalize().ok()?);
        match inside(given).or_else(real) {
            Some(rest) => (rest, None),
            None => (path.into(), Some("Outside this worktree".into())),
        }
    }

    /// A file named in full, also one that is ignored or not listed yet.
    fn exact(&self, name: &str) -> Option<Arc<Row>> {
        let path = Path::new(name);
        let plain = path.components().all(|c| matches!(c, Component::Normal(_)));
        if name.is_empty() || !plain {
            return None;
        }
        let full = self.root.join(path);
        let regular = full.symlink_metadata().is_ok_and(|m| m.is_file());
        (regular && full.canonicalize().ok()? == full).then(|| {
            Arc::new(Row {
                path: path.into(),
                text: clean(name),
            })
        })
    }

    fn publish(&mut self, target: Target, path: &str, error: Option<String>) -> Found {
        let rows = &self.rows;
        let order = |a: &(i64, usize, usize), b: &(i64, usize, usize)| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then_with(|| rows[a.2].path.cmp(&rows[b.2].path))
        };
        if self.scored.len() > SHOWN {
            self.scored.select_nth_unstable_by(SHOWN, order);
        }
        let shown = self.scored.len().min(SHOWN);
        self.scored[..shown].sort_unstable_by(order);
        let mut found: Vec<_> = self.scored[..shown]
            .iter()
            .map(|&(_, _, i)| self.rows[i].clone())
            .collect();
        let mut place = target.place;
        // A name can itself end in what looks like a line number.
        let whole = place.and_then(|_| self.exact(self.text.trim()));
        if whole.is_some() {
            place = None;
        }
        let mut matches = self.scored.len();
        if let Some(row) = whole.or_else(|| self.exact(path)) {
            let known = found.iter().position(|r| r.path == row.path);
            match known {
                Some(i) => {
                    found.remove(i);
                }
                None => matches += 1,
            }
            found.insert(0, row);
        }
        Found {
            query: self.number,
            rows: found,
            matches,
            files: self.rows.len(),
            listing: self.listing,
            more: self.more,
            place,
            error: self.error.clone().or(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::ffi::OsStringExt};

    fn wait(index: &Index, done: impl Fn(&Found) -> bool) -> Found {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(found) = index.take().filter(&done) {
                return found;
            }
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn names(found: &Found) -> Vec<&str> {
        found.rows.iter().map(|r| r.text.as_str()).collect()
    }

    fn worktree() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        crate::testing::git(&root, &["init", "-q"]);
        for folder in ["src", "out"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        for file in [".gitignore", "src/main.rs", "src/a:7", "out/main.js"] {
            fs::write(root.join(file), "out\n").unwrap();
        }
        (dir, root)
    }

    #[test]
    fn both_programs_leave_out_ignored_files_until_asked() {
        let (_dir, root) = worktree();
        for rg in ["rg", "no-such-ripgrep"] {
            let recent = vec![PathBuf::from("src/main.rs")];
            let index = Index::with(root.clone(), recent, false, rg);
            let found = wait(&index, |f| !f.listing);
            assert_eq!(names(&found), ["src/main.rs", ".gitignore", "src/a:7"]);
            assert_eq!(found.error, None);
            let index = Index::with(root.clone(), vec![], true, rg);
            index.search(1, "main");
            let found = wait(&index, |f| !f.listing && f.query == 1);
            assert_eq!(names(&found), ["out/main.js", "src/main.rs"]);
        }
    }

    #[test]
    fn a_path_in_full_wins_over_its_line_number_and_over_ignore_rules() {
        let (_dir, root) = worktree();
        let index = Index::start(root.clone(), vec![], false);
        let search = |n, text: &str| {
            index.search(n, text);
            wait(&index, |f| f.query == n && !f.listing)
        };
        let found = search(1, "out/main.js:3");
        assert_eq!(names(&found), ["out/main.js"]);
        assert_eq!(found.place, Some(Place::line(2)));
        let found = search(2, "src/a:7");
        assert_eq!((names(&found)[0], found.place), ("src/a:7", None));
        let found = search(3, &format!("{}/src/main.rs:1:2: error", root.display()));
        assert_eq!(names(&found), ["src/main.rs"]);
        let found = search(4, "/etc/hostname");
        assert_eq!(found.error.as_deref(), Some("Outside this worktree"));
        assert!(search(5, "../main.rs").rows.is_empty());
    }

    #[test]
    fn names_that_are_not_text_still_open() {
        let (_dir, root) = worktree();
        let name = PathBuf::from(std::ffi::OsString::from_vec(b"n\xffl\nq".to_vec()));
        fs::write(root.join(&name), "x").unwrap();
        let index = Index::start(root, vec![], false);
        index.search(1, "nlq");
        let found = wait(&index, |f| f.query == 1 && !f.listing);
        assert_eq!(found.rows[0].path, name);
        assert!(!found.rows[0].text.contains(char::is_control));
    }

    #[test]
    fn a_new_query_replaces_the_old_one_between_chunks() {
        let (send, messages) = mpsc::channel();
        let mut matcher = Matcher::new("/none".into(), vec![]);
        let rows = (0..3 * CHUNK).map(|i| Row {
            path: format!("dir/{i}").into(),
            text: format!("dir/{i}"),
        });
        send.send(Message::Files(rows.collect())).unwrap();
        send.send(Message::Query(1, "zzz".into())).unwrap();
        send.send(Message::Query(2, "777".into())).unwrap();
        let found = matcher.next(&messages).unwrap();
        assert_eq!((found.query, found.rows[0].text.as_str()), (2, "dir/777"));
        send.send(Message::Query(3, String::new())).unwrap();
        let found = matcher.next(&messages).unwrap();
        assert_eq!((found.rows.len(), found.matches), (SHOWN, 3 * CHUNK));
        drop(send);
        assert!(matcher.next(&messages).is_none());
    }

    /// The time this thread ran. Waiting for a processor does not count.
    fn worked() -> Duration {
        use nix::libc;
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: time is an initialized timespec that outlives the call.
        let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }

    #[test]
    #[ignore = "a measurement, run it with --release"]
    fn two_hundred_thousand_paths_are_searched_within_a_few_frames() {
        let (send, messages) = mpsc::channel();
        let mut matcher = Matcher::new("/none".into(), vec![]);
        let rows = (0..200_000).map(|i| {
            let text = format!("packages/module-{}/src/components/view_{i}.rs", i % 977);
            Row {
                path: text.clone().into(),
                text,
            }
        });
        send.send(Message::Files(rows.collect())).unwrap();
        // A plain pass over the same rows, in the same moment on the same
        // processor, says how much work the search is on any machine.
        let plain = |rows: &[Arc<Row>]| {
            let start = worked();
            let found = rows
                .iter()
                .filter(|r| r.text.to_lowercase().contains("view_1999"));
            assert!(std::hint::black_box(found.count()) <= rows.len());
            worked() - start
        };
        for query in ["", "m", "mod", "modview9", "view_1999"] {
            // A round that moved to a slower processor halfway is not the least.
            let (passes, took) = (0..5)
                .map(|n| {
                    send.send(Message::Query(n, query.to_string())).unwrap();
                    let before = plain(&matcher.rows);
                    let start = worked();
                    let found = matcher.next(&messages).unwrap();
                    let took = worked() - start;
                    assert_eq!((found.query, found.files), (n, 200_000));
                    let around = before.min(plain(&matcher.rows));
                    (took.as_secs_f64() / around.as_secs_f64(), took)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap();
            println!("{query}: {passes:.1} plain passes, {took:?}");
            assert!(passes < 30.0, "{query}: {passes:.1}, {took:?}");
        }
    }
}
