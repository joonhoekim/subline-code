//! One search over the contents of a worktree: `rg`, or `git grep` without it.
//! Dropping a `Run` ends its program.
use super::pattern::{self, Glob};
use crate::sessions::{clean, reorders};
use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    ops::Range,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

/// Matching lines. More than this is a sign that the query needs a word more.
pub const LIMIT: usize = 5000;
/// Bytes kept of a line, starting a little before its first match.
const WINDOW: usize = 512;
const BEFORE: usize = 60;
const NAME: usize = 16 * 1024;
/// What marks a match in the output. Both programs are told to use red.
const RED: &[u8] = b"31";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub text: String,
    pub include: String,
    pub exclude: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    /// Counted from zero.
    pub line: usize,
    /// The bytes of the file's line before the first match.
    pub column: usize,
    pub text: String,
    /// Matches in `text`.
    pub ranges: Vec<Range<usize>>,
}

pub enum Update {
    Started(&'static str),
    Hits(Vec<Hit>),
    /// True when the limit ended it.
    Done(Result<bool, String>),
}

#[derive(Default)]
struct Process {
    stopped: bool,
    child: Option<Child>,
}

pub struct Run {
    updates: Receiver<Update>,
    process: Arc<Mutex<Process>>,
}

impl Run {
    pub fn start(root: PathBuf, request: Request) -> Self {
        Self::with(root, request, "rg", LIMIT)
    }

    fn with(root: PathBuf, request: Request, rg: &'static str, limit: usize) -> Self {
        // A full channel holds the program back while the window is busy.
        let (send, updates) = mpsc::sync_channel(16);
        let process = Arc::new(Mutex::new(Process::default()));
        let shared = process.clone();
        thread::spawn(move || {
            let result = search(&root, &request, rg, limit, &shared, &send);
            let _ = send.send(Update::Done(result));
        });
        Self { updates, process }
    }

    pub fn next(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let mut process = self.process.lock().unwrap();
        process.stopped = true;
        if let Some(child) = &mut process.child {
            let _ = child.kill();
        }
    }
}

fn ripgrep(program: &str, request: &Request, include: &[Glob], exclude: &[Glob]) -> Command {
    let mut c = Command::new(program);
    c.args(["--no-config", "--hidden", "--no-require-git"]);
    c.args(["--null", "--line-number", "--column", "--no-heading"]);
    c.args(["--with-filename", "--color=always", "--colors=match:none"]);
    c.args(["--colors=match:fg:red", "--colors=path:none"]);
    c.args(["--colors=line:none", "--colors=column:none"]);
    if !include.is_empty() {
        // A file named by --glob is searched even when Git ignores it. Rules of
        // an ignore file rank below those of the worktree instead.
        c.arg("--ignore-file=/dev/stdin");
    }
    for glob in exclude {
        c.arg(format!("--glob=!{}", glob.ripgrep()));
    }
    // The last matching rule wins.
    c.arg("--glob=!.git");
    if !request.case {
        c.arg("--ignore-case");
    }
    if request.word {
        c.arg("--word-regexp");
    }
    if !request.regex {
        c.arg("--fixed-strings");
    }
    c.arg("-e").arg(&request.text).args(["--", "."]);
    c
}

/// Ignore everything but the patterns.
fn only(include: &[Glob]) -> String {
    let mut rules = String::from("*\n!*/\n");
    for glob in include {
        rules += &format!("!{}\n", glob.ripgrep());
    }
    rules
}

fn git(root: &Path, request: &Request, include: &[Glob], exclude: &[Glob]) -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "core.fsmonitor=false", "-c", "color.grep.match=red"]);
    for part in ["filename", "linenumber", "column", "separator", "selected"] {
        c.arg("-c").arg(format!("color.grep.{part}=normal"));
    }
    c.args(["-c", "color.grep.context=normal", "grep"]);
    // A folder that is not a repository can be searched too.
    let mut probe = Command::new("git");
    probe.args(["rev-parse", "--is-inside-work-tree"]);
    let inside = quiet(&mut probe, root)
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if inside {
        c.arg("--untracked");
    } else {
        c.args(["--no-index", "--exclude-standard"]);
    }
    c.args(["-z", "-n", "--column", "-I", "--color=always"]);
    if !request.case {
        c.arg("-i");
    }
    if request.word {
        c.arg("-w");
    }
    c.arg(if request.regex { "-E" } else { "-F" });
    c.arg("-e").arg(&request.text).arg("--");
    if include.is_empty() {
        c.arg(".");
    }
    c.args(include.iter().map(|g| format!(":(glob){}", g.git())));
    c.args(
        exclude
            .iter()
            .map(|g| format!(":(exclude,glob){}", g.git())),
    );
    c
}

fn quiet<'a>(command: &'a mut Command, root: &Path) -> &'a mut Command {
    command
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
}

fn search(
    root: &Path,
    request: &Request,
    rg: &str,
    limit: usize,
    process: &Mutex<Process>,
    send: &SyncSender<Update>,
) -> Result<bool, String> {
    let include = pattern::parse(&request.include)?;
    let exclude = pattern::parse(&request.exclude)?;
    if !root.is_dir() {
        return Err("The worktree is not there any more".into());
    }
    let (mut started, mut input) = (None, None);
    for name in ["rg", "git grep"] {
        let mut command = if name == "rg" {
            ripgrep(rg, request, &include, &exclude)
        } else {
            git(root, request, &include, &exclude)
        };
        quiet(&mut command, root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let rules = name == "rg" && !include.is_empty();
        if rules {
            command.stdin(Stdio::piped());
        }
        let mut process = process.lock().unwrap();
        if process.stopped {
            return Ok(false);
        }
        match command.spawn() {
            Ok(mut child) => {
                input = child.stdin.take();
                started = Some((name, child.stdout.take(), child.stderr.take()));
                process.child = Some(child);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(clean(&format!("Cannot search · {e}"))),
        }
    }
    let Some((name, Some(output), Some(errors))) = started else {
        return Err("Install ripgrep or Git to search".into());
    };
    let _ = send.send(Update::Started(name));
    if let Some(mut input) = input {
        // A program that ended early says why itself.
        let _ = input.write_all(only(&include).as_bytes());
    }
    let wanted = |path: &Path| {
        let path = path.to_string_lossy();
        name != "rg" || include.is_empty() || include.iter().any(|g| g.matches(&path))
    };
    let errors = thread::spawn(move || first_error(errors));
    let read = read(output, limit, wanted, send);
    let child = process.lock().unwrap().child.take();
    let status = child.map(|mut child| {
        if !matches!(read, Ok((_, false))) {
            let _ = child.kill();
        }
        child.wait()
    });
    let message = errors.join().unwrap_or_default();
    let (count, limited) = read.map_err(|e| clean(&format!("Cannot search · {e}")))?;
    // 1 means no match. Anything else can also be one unreadable folder, which
    // does not take away from what was found.
    let failed = matches!(status, Some(Ok(s)) if !matches!(s.code(), Some(0 | 1)));
    if failed && count == 0 && !limited {
        return Err(if message.is_empty() {
            format!("{name} failed")
        } else {
            message
        });
    }
    Ok(limited)
}

/// The line that says what is wrong, without the program's name. The rest is
/// read so that the program never waits for it.
fn first_error(mut errors: impl Read) -> String {
    let mut text = vec![];
    let _ = errors.by_ref().take(8192).read_to_end(&mut text);
    let _ = io::copy(&mut errors, &mut io::sink());
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.clone().next().unwrap_or_default();
    // For a bad expression rg prints the position first and the reason last.
    let line = lines.find(|l| l.starts_with("error:")).unwrap_or(first);
    let line = line
        .trim_start_matches("rg: ")
        .trim_start_matches("fatal: ");
    clean(line)
}

fn read(
    output: impl Read,
    limit: usize,
    wanted: impl Fn(&Path) -> bool,
    send: &SyncSender<Update>,
) -> io::Result<(usize, bool)> {
    let mut output = BufReader::with_capacity(64 * 1024, output);
    let (mut batch, mut count) = (vec![], 0);
    let mut sent = Instant::now();
    let mut limited = false;
    while let Some(hit) = record(&mut output)? {
        if !wanted(&hit.path) {
            continue;
        }
        if count == limit {
            limited = true;
            break;
        }
        count += 1;
        batch.push(hit);
        if batch.len() == 256 || sent.elapsed() > Duration::from_millis(80) {
            if send.send(Update::Hits(std::mem::take(&mut batch))).is_err() {
                break;
            }
            sent = Instant::now();
        }
    }
    let _ = send.send(Update::Hits(batch));
    Ok((count, limited))
}

/// Read to `end`, which is left out. None at the end of the output.
fn until(output: &mut impl BufRead, end: u8, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = vec![];
    output.take(limit as u64).read_until(end, &mut bytes)?;
    if bytes.last() == Some(&end) {
        bytes.pop();
        return Ok(Some(bytes));
    }
    if bytes.len() == limit {
        return Err(io::Error::other("unexpected search output"));
    }
    Ok(None)
}

/// `path NUL line sep column sep text LF`, where sep is a colon or NUL.
fn record(output: &mut impl BufRead) -> io::Result<Option<Hit>> {
    loop {
        let Some(name) = until(output, 0, NAME)? else {
            return Ok(None);
        };
        // A binary file ends with a note, in a line of its own without NUL.
        let note = b" byte around offset ";
        let from = name
            .windows(note.len())
            .rposition(|w| w == note)
            .and_then(|at| Some(at + name[at..].iter().position(|&b| b == b'\n')? + 1))
            .unwrap_or(0);
        let name = &name[from..];
        // `rg` resets the colour around a name. Any other sequence is the name's.
        let reset = b"\x1b[0m";
        let name = name
            .strip_prefix(reset)
            .map_or(name, |n| n.strip_suffix(reset).unwrap_or(n));
        let name = name.strip_prefix(b"./").unwrap_or(name);
        let (Some(line), Some(column)) = (number(output)?, number(output)?) else {
            // Not a match. Drop what is left of the line.
            text(output, 0)?;
            continue;
        };
        let column = column.saturating_sub(1);
        let (text, ranges) = text(output, column)?;
        return Ok(Some(Hit {
            path: PathBuf::from(OsStr::from_bytes(name)),
            line: line.saturating_sub(1),
            column,
            text,
            ranges,
        }));
    }
}

fn byte(output: &mut impl BufRead) -> io::Result<Option<u8>> {
    let next = output.fill_buf()?.first().copied();
    if next.is_some() {
        output.consume(1);
    }
    Ok(next)
}

/// The parameters of a colour sequence after its ESC.
fn colour(output: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    if output.fill_buf()?.first() != Some(&b'[') {
        return Ok(None);
    }
    output.consume(1);
    let mut value = vec![];
    while let Some(&b) = output.fill_buf()?.first() {
        if b != b'm' && b != b';' && !b.is_ascii_digit() || value.len() > 16 {
            return Ok(None);
        }
        output.consume(1);
        if b == b'm' {
            return Ok(Some(value));
        }
        value.push(b);
    }
    Ok(None)
}

fn number(output: &mut impl BufRead) -> io::Result<Option<usize>> {
    let mut value: Option<usize> = None;
    while let Some(b) = byte(output)? {
        match b {
            b'0'..=b'9' => {
                let digit = usize::from(b - b'0');
                value = value
                    .unwrap_or(0)
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(digit));
            }
            0x1b => {
                colour(output)?;
            }
            _ => break,
        }
    }
    Ok(value)
}

/// The part of the line around `column` and the matches in it. The rest of a
/// line of any length is skipped, never held.
fn text(output: &mut impl BufRead, column: usize) -> io::Result<(String, Vec<Range<usize>>)> {
    let from = if column > BEFORE * 2 {
        column - BEFORE
    } else {
        0
    };
    // Pieces of text, and whether each matched.
    let mut pieces: Vec<(Vec<u8>, bool)> = vec![];
    let (mut at, mut matched, mut more) = (0, false, false);
    while let Some(b) = byte(output)? {
        match b {
            b'\n' => break,
            0x1b => {
                if let Some(value) = colour(output)? {
                    matched = value == RED;
                    continue;
                }
            }
            _ => {}
        }
        if at >= from + WINDOW {
            more = true;
            let rest = output.fill_buf()?;
            let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            output.consume(end);
            continue;
        }
        if at >= from {
            match pieces.last_mut() {
                Some((piece, same)) if *same == matched => piece.push(b),
                _ => pieces.push((vec![b], matched)),
            }
        }
        at += 1;
    }
    // Do not begin or end in the middle of a character.
    if from > 0
        && let Some((first, _)) = pieces.first_mut()
    {
        let cut = first.iter().take(3).take_while(|&&b| b & 0xc0 == 0x80);
        let cut = cut.count();
        first.drain(..cut);
    }
    if !more
        && let Some((last, _)) = pieces.last_mut()
        && last.last() == Some(&b'\r')
    {
        last.pop();
    }
    let mut text = String::from(if from > 0 { "…" } else { "" });
    let mut ranges = vec![];
    for (bytes, matched) in pieces {
        let start = text.len();
        let piece = String::from_utf8_lossy(&bytes);
        text += &piece
            .replace('\t', "    ")
            .replace(|c: char| c.is_control() || reorders(c), "�");
        if matched && text.len() > start {
            ranges.push(start..text.len());
        }
    }
    if more {
        text.push('…');
    }
    // Indentation says little here and costs a narrow pane its width.
    let lead = text.len() - text.trim_start().len();
    let lead = ranges.first().map_or(lead, |r| lead.min(r.start));
    text.drain(..lead);
    for range in &mut ranges {
        *range = range.start - lead..range.end - lead;
    }
    Ok((text, ranges))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::ffi::OsStringExt};

    fn collect(run: &Run) -> (Vec<Hit>, &'static str, Result<bool, String>) {
        let end = Instant::now() + Duration::from_secs(20);
        let (mut hits, mut tool) = (vec![], "");
        loop {
            match run.next() {
                Some(Update::Started(name)) => tool = name,
                Some(Update::Hits(more)) => hits.extend(more),
                Some(Update::Done(result)) => {
                    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
                    return (hits, tool, result);
                }
                None => {
                    assert!(Instant::now() < end, "timed out");
                    thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    fn request(text: &str) -> Request {
        Request {
            text: text.into(),
            ..Default::default()
        }
    }

    fn tools() -> [&'static str; 2] {
        ["rg", "no-such-ripgrep"]
    }

    fn lines(root: &Path, request: &Request, rg: &'static str) -> Vec<String> {
        let (hits, _, result) = collect(&Run::with(root.into(), request.clone(), rg, 100));
        assert_eq!(result, Ok(false), "{request:?}");
        hits.iter()
            .map(|h| format!("{}:{}", h.path.display(), h.line + 1))
            .collect()
    }

    fn worktree(repository: bool) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        if repository {
            crate::testing::git(&root, &["init", "-q"]);
        }
        fs::create_dir_all(root.join("src/deep")).unwrap();
        for (name, text) in [
            (".gitignore", "*.log\n"),
            ("src/a.rs", "\tlet Foo = foo(bar);\r\nfoobar\n"),
            ("src/deep/b.ts", "f.o\nfoo\n"),
            ("notes.log", "foo\n"),
            ("-dash", "-foo\n"),
            ("src/deep/build.log", "foo\n"),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn both_programs_find_the_same_lines_with_every_option() {
        for repository in [true, false] {
            let (_dir, root) = worktree(repository);
            for rg in tools() {
                let find = |r: Request| lines(&root, &r, rg);
                assert_eq!(
                    find(request("foo")),
                    ["-dash:1", "src/a.rs:1", "src/a.rs:2", "src/deep/b.ts:2"]
                );
                assert_eq!(find(request("f.o")), ["src/deep/b.ts:1"]);
                assert_eq!(find(request("-foo")), ["-dash:1"]);
                assert_eq!(find(request("absent")), [""; 0]);
                let case = Request {
                    case: true,
                    ..request("Foo")
                };
                assert_eq!(find(case), ["src/a.rs:1"]);
                let word = Request {
                    word: true,
                    include: "src".into(),
                    ..request("foo")
                };
                assert_eq!(find(word), ["src/a.rs:1", "src/deep/b.ts:2"]);
                let regex = Request {
                    regex: true,
                    include: "*.{rs,ts}, -dash".into(),
                    exclude: "src/deep".into(),
                    ..request("^fo+")
                };
                assert_eq!(find(regex), ["src/a.rs:2"]);
            }
        }
    }

    #[test]
    fn a_pattern_does_not_bring_back_what_git_ignores() {
        for repository in [true, false] {
            let (_dir, root) = worktree(repository);
            fs::write(root.join(".gitignore"), "*.log\nbuild/\n*.tmp\n!keep.tmp\n").unwrap();
            fs::create_dir(root.join("src/build")).unwrap();
            for name in ["src/build/c.rs", "keep.tmp"] {
                fs::write(root.join(name), "foo\n").unwrap();
            }
            for rg in tools() {
                let find = |include: &str| {
                    let include = include.into();
                    lines(
                        &root,
                        &Request {
                            include,
                            ..request("foo")
                        },
                        rg,
                    )
                };
                let src = ["src/a.rs:1", "src/a.rs:2", "src/deep/b.ts:2"];
                assert_eq!(find("src"), src, "{rg}");
                assert_eq!(find("/src/"), src, "{rg}");
                assert_eq!(find("*.log, build"), [""; 0], "{rg}");
                assert_eq!(find("*.rs"), ["src/a.rs:1", "src/a.rs:2"], "{rg}");
            }
        }
    }

    #[test]
    fn a_worktree_that_is_gone_is_named_as_the_reason() {
        let (dir, root) = worktree(false);
        drop(dir);
        let (_, _, result) = collect(&Run::start(root, request("foo")));
        assert!(result.unwrap_err().contains("not there"));
    }

    #[test]
    fn a_hit_names_its_place_and_marks_every_match() {
        let (_dir, root) = worktree(true);
        for (rg, name) in tools().into_iter().zip(["rg", "git grep"]) {
            let run = Run::with(root.clone(), request("foo"), rg, 100);
            let (hits, tool, _) = collect(&run);
            assert_eq!(tool, name);
            let hit = &hits[1];
            assert_eq!((hit.line, hit.column), (0, 5));
            assert_eq!(hit.text, "let Foo = foo(bar);");
            let marked: Vec<_> = hit.ranges.iter().map(|r| &hit.text[r.clone()]).collect();
            assert_eq!(marked, ["Foo", "foo"]);
        }
    }

    #[test]
    fn binary_files_long_lines_and_odd_names_do_no_harm() {
        let (_dir, root) = worktree(true);
        let name = PathBuf::from(std::ffi::OsString::from_vec(b"n\xffl\nq".to_vec()));
        fs::write(root.join(&name), "needle").unwrap();
        let colour = Path::new("a\x1b[31mb\u{202e}c");
        fs::write(root.join(colour), "needle").unwrap();
        fs::write(root.join("binary"), b"\0 needle\n").unwrap();
        // The null byte comes after what the programs look at first.
        let mut late = b"needle\n".to_vec();
        late.extend(b"text\n".repeat(60_000));
        late.push(0);
        fs::write(root.join("late"), late).unwrap();
        let long = format!("{}한needle{}", "é".repeat(400_000), "x".repeat(400_000));
        fs::write(root.join("long"), long).unwrap();
        fs::write(root.join("escape"), "\x1b]0;x\x07 needle \x1b[2J\u{202e}").unwrap();
        for rg in tools() {
            let (hits, _, result) = collect(&Run::with(root.clone(), request("needle"), rg, 100));
            assert_eq!(result, Ok(false));
            let find = |name: &Path| hits.iter().find(|h| h.path == name);
            assert_eq!(find(&name).unwrap().text, "needle");
            assert!(find(colour).is_some(), "the file opens by its real name");
            assert!(find(Path::new("binary")).is_none());
            let long = find(Path::new("long")).unwrap();
            assert_eq!(long.column, 800_003);
            assert!(long.text.len() < 2 * WINDOW && !long.text.contains('�'));
            assert_eq!(&long.text[long.ranges[0].clone()], "needle");
            let escape = find(Path::new("escape")).unwrap();
            assert!(!escape.text.contains(char::is_control));
            assert!(!escape.text.contains(reorders));
        }
    }

    #[test]
    fn the_limit_and_a_bad_expression_are_reported() {
        let (_dir, root) = worktree(true);
        for rg in tools() {
            let (hits, _, result) = collect(&Run::with(root.clone(), request("foo"), rg, 2));
            assert_eq!((hits.len(), result), (2, Ok(true)));
            let bad = Request {
                regex: true,
                ..request("(foo")
            };
            let (_, _, result) = collect(&Run::with(root.clone(), bad, rg, 2));
            let error = result.unwrap_err();
            assert!(error.contains("nclosed") || error.contains('('), "{error}");
        }
    }

    #[test]
    fn dropping_a_search_ends_its_program() {
        let (_dir, root) = worktree(true);
        fs::write(root.join("many"), "foo\n".repeat(2_000_000)).unwrap();
        let run = Run::with(root, request("foo"), "rg", usize::MAX);
        let process = run.process.clone();
        let end = Instant::now() + Duration::from_secs(20);
        while process.lock().unwrap().child.is_none() {
            assert!(Instant::now() < end, "timed out");
            thread::yield_now();
        }
        drop(run);
        // The reading thread lets go once the program is gone.
        while Arc::strong_count(&process) > 1 {
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(2));
        }
        assert!(process.lock().unwrap().child.is_none());
    }
}
