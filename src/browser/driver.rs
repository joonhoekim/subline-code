#![doc = include_str!("driver/README.md")]
mod act;
mod device;
mod keys;
mod logs;
mod pipe;
mod secrets;
mod snapshot;
mod state;
#[cfg(test)]
mod tests;

pub(crate) use act::Look;
pub(super) use act::Report;
use anyhow::{Context, Result, bail, ensure};
pub(crate) use device::View;
#[cfg(test)]
pub(crate) use logs::Line;
pub(crate) use logs::Page as Log;
use pipe::Pipe;
use serde_json::{Value, json};
use snapshot::Refs;
pub(crate) use snapshot::quote;
use state::{DialogOpen, State, Tab};
use std::{
    env,
    fs::Permissions,
    os::{
        fd::{AsRawFd, RawFd},
        unix::fs::PermissionsExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_core::browser_origin;
use tempfile::TempDir;

/// For one action on a page that answers.
const ACTION: Duration = Duration::from_secs(5);
/// For a page to arrive. Below the time a command waits for its answer.
const LOAD: Duration = Duration::from_secs(15);
/// For the browser to answer at all.
const START: Duration = Duration::from_secs(20);
const SCRIPT: &str = include_str!("driver/page.js");

pub(super) struct Browser {
    pipe: Pipe,
    child: Child,
    _profile: TempDir,
    state: State,
    /// The tab that commands act on.
    target: String,
    refs: Refs,
    local_only: bool,
    headless: bool,
}

/// A frame of the current tab. The first one is the page itself.
#[derive(Clone, Debug, Default)]
struct Frame {
    id: String,
    loader: String,
    url: String,
    session: String,
    parent: Option<usize>,
    /// The frame's element in its parent.
    owner: Option<u64>,
}

/// Drop what could move the cursor, hide text or reorder it.
pub(super) fn shown(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

fn executable() -> Result<PathBuf> {
    if let Some(path) = env::var_os("SUBLINE_CODE_BROWSER") {
        ensure!(
            Path::new(&path).is_absolute(),
            "SUBLINE_CODE_BROWSER must be absolute"
        );
        return Ok(path.into());
    }
    #[cfg(target_os = "macos")]
    for path in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ] {
        if Path::new(path).is_file() {
            return Ok(path.into());
        }
    }
    let path = env::var_os("PATH").unwrap_or_default();
    for name in [
        "google-chrome",
        "chromium",
        "google-chrome-stable",
        "chromium-browser",
    ] {
        for dir in env::split_paths(&path).filter(|p| p.is_absolute()) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!("set SUBLINE_CODE_BROWSER to the absolute path of Chrome or Chromium")
}

fn start(profile: &Path, headless: bool) -> Result<(Pipe, Child)> {
    let mut cmd = Command::new(executable()?);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear()
        .args([
            "--remote-debugging-pipe",
            "--no-startup-window",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-extensions",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
            "--password-store=basic",
            "--use-mock-keychain",
        ]);
    for name in [
        "PATH",
        "HOME",
        "LANG",
        "LC_ALL",
        "TMPDIR",
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_DIRS",
        "DBUS_SESSION_BUS_ADDRESS",
        "NIXOS_OZONE_WL",
    ] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
    let mut arg = std::ffi::OsString::from("--user-data-dir=");
    arg.push(profile);
    cmd.arg(arg);
    if headless {
        cmd.args(["--headless", "--window-size=1280,800"]);
    }
    Pipe::spawn(&mut cmd).context("cannot launch Chrome or Chromium")
}

impl Browser {
    pub(super) fn launch(url: &str, dir: &Path, headless: bool, local_only: bool) -> Result<Self> {
        browser_origin(url, local_only)?;
        let profile = tempfile::Builder::new()
            .prefix("slc-browser-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(dir)?;
        let (pipe, child) = start(&profile.path().canonicalize()?, headless)?;
        let mut browser = Self {
            pipe,
            child,
            _profile: profile,
            state: State::new(),
            target: String::new(),
            refs: Refs::default(),
            local_only,
            headless,
        };
        let deadline = Instant::now() + START;
        // Attach to each tab before it runs, so its log starts at the beginning.
        browser.whole(
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
                // Chrome's own extensions and panels are not pages.
                "filter": [{"type": "page"}]}),
            deadline,
        )?;
        browser.whole(
            "Target.setDiscoverTargets",
            json!({"discover": true}),
            deadline,
        )?;
        // A page must not leave files in the user's own download folder.
        browser.whole(
            "Browser.setDownloadBehavior",
            json!({"behavior": "deny", "eventsEnabled": true}),
            deadline,
        )?;
        browser.target = browser.create(deadline)?;
        // A first start can be slow, for example to index fonts. The page has its own time.
        browser.arrive(url, Instant::now() + LOAD)?;
        browser.place(true)?;
        Ok(browser)
    }

    pub(super) fn headless(&self) -> bool {
        self.headless
    }

    /// A command may ask for the stricter rule. It lasts for that command.
    pub(super) fn restrict(&mut self, local_only: bool) {
        self.local_only = local_only;
    }

    /// Something to watch for events between commands.
    pub(super) fn events(&self) -> RawFd {
        self.pipe.as_raw_fd()
    }

    /// Take in what the browser has sent since the last command.
    pub(super) fn listen(&mut self) -> Result<()> {
        self.pipe.pump(Duration::ZERO, &mut self.state)
    }

    /// A request to the browser and not to one of its pages.
    fn whole(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        self.pipe
            .call(None, method, params, deadline, &mut self.state)
    }

    fn on(
        &mut self,
        session: &str,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value> {
        self.pipe
            .call(Some(session), method, params, deadline, &mut self.state)
    }

    fn page(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        let session = self.tab()?.session.clone();
        self.on(&session, method, params, deadline)
    }

    fn pause(&mut self, time: Duration) -> Result<()> {
        self.pipe.pump(time, &mut self.state)
    }

    fn create(&mut self, deadline: Instant) -> Result<String> {
        let created = self.whole(
            "Target.createTarget",
            json!({"url": "about:blank"}),
            deadline,
        )?;
        let target = created["targetId"]
            .as_str()
            .context("missing browser target")?
            .to_owned();
        while self.state.tab(&target).is_none() {
            ensure!(Instant::now() < deadline, "the new tab did not start");
            self.pause(Duration::from_millis(25))?;
        }
        // A navigation that overtakes the setup of a new tab moves it to another
        // process, where it waits for a debugger that has already answered.
        let session = self.state.tab(&target).map(|t| t.session.clone());
        self.on(
            &session.context("the new tab closed")?,
            "Runtime.evaluate",
            json!({"expression": "0"}),
            deadline,
        )?;
        Ok(target)
    }

    fn tab(&self) -> Result<&Tab> {
        self.state.tab(&self.target).with_context(|| {
            if self.state.tabs.is_empty() {
                "the browser has no open tab".to_owned()
            } else {
                format!(
                    "the current tab has closed. Choose another with slc browser tab N\n{}",
                    self.tabs()
                )
            }
        })
    }

    /// The current tab, when its page can answer.
    fn ready(&mut self) -> Result<&Tab> {
        self.listen()?;
        let tab = self.tab()?;
        if let Some(dialog) = &tab.dialog {
            bail!(
                "a dialog holds the page: {} {}. Answer with slc browser dialog accept [TEXT] or slc browser dialog dismiss",
                dialog.kind,
                quote(&dialog.message)
            );
        }
        ensure!(
            !tab.crashed,
            "the page crashed. Use slc browser reload or slc browser open URL"
        );
        Ok(tab)
    }

    // The page cannot override DOM accessors in our isolated world. Pass all
    // caller data as values. Never build executable source from selectors or text.
    fn script(
        &mut self,
        session: &str,
        place: (&str, Value),
        by_value: bool,
        op: &str,
        args: &[Value],
        deadline: Instant,
    ) -> Result<Value> {
        let mut all = vec![json!({"value": op})];
        all.extend(args.iter().map(|v| json!({"value": v})));
        let mut params = json!({
            "functionDeclaration": SCRIPT,
            "arguments": all,
            "returnByValue": by_value,
        });
        params[place.0] = place.1;
        let mut result = self.on(session, "Runtime.callFunctionOn", params, deadline)?;
        ensure!(
            result.get("exceptionDetails").is_none(),
            "browser page operation failed"
        );
        Ok(result["result"].take())
    }

    fn world(&mut self, frame: &Frame, deadline: Instant) -> Result<u64> {
        let world = self.on(
            &frame.session,
            "Page.createIsolatedWorld",
            json!({"frameId": frame.id, "worldName": "slc"}),
            deadline,
        )?;
        world["executionContextId"]
            .as_u64()
            .context("missing page context")
    }

    /// Run one of the page operations in a frame.
    fn ask(&mut self, frame: &Frame, op: &str, args: &[Value], deadline: Instant) -> Result<Value> {
        let context = self.world(frame, deadline)?;
        let place = ("executionContextId", json!(context));
        Ok(self.script(&frame.session, place, true, op, args, deadline)?["value"].take())
    }

    fn main(&self) -> Result<Frame> {
        let tab = self.tab()?;
        Ok(Frame {
            id: tab.target.clone(),
            loader: tab.loader.clone(),
            url: tab.url.clone(),
            session: tab.session.clone(),
            ..Frame::default()
        })
    }

    /// Address, whether it is ready for use or complete, and title.
    fn document(&mut self, deadline: Instant) -> Result<(String, String, String)> {
        let main = self.main()?;
        let info = self.ask(&main, "document", &[], deadline)?;
        let part = |i: usize| info[i].as_str().map(str::to_owned);
        Ok((
            part(0).context("missing page URL")?,
            part(1).unwrap_or_default(),
            part(2).unwrap_or_default(),
        ))
    }

    fn current(&mut self, deadline: Instant) -> Result<(String, String)> {
        self.ready()?;
        let (url, _, title) = self.document(deadline)?;
        ensure!(
            !url.starts_with("chrome-error:"),
            "the page did not load. Use slc browser reload or slc browser open URL"
        );
        browser_origin(&url, self.local_only)?;
        Ok((url, title))
    }

    pub(super) fn url(&mut self) -> Result<String> {
        Ok(self.current(Instant::now() + ACTION)?.0)
    }

    /// The dialog that holds the page and how to answer it.
    fn held(&self) -> Option<String> {
        let open = self.tab().ok()?.dialog.as_ref()?;
        Some(format!(
            "The page asks with a dialog: {} {}. Answer with slc browser dialog accept [TEXT] or slc browser dialog dismiss.",
            open.kind,
            quote(&open.message)
        ))
    }

    /// The title an event brings is often still the address. Chrome knows the
    /// later one without asking the page, which may be busy.
    pub(super) fn titles(&mut self) {
        let soon = Instant::now() + Duration::from_secs(1);
        let Ok(all) = self.whole("Target.getTargets", json!({}), soon) else {
            return;
        };
        for info in all["targetInfos"].as_array().into_iter().flatten() {
            if let Some(title) = info["title"].as_str()
                && let Some(tab) = self
                    .state
                    .tabs
                    .iter_mut()
                    .find(|t| info["targetId"] == t.target.as_str())
            {
                tab.title = title.to_owned();
            }
        }
    }

    /// The document commands act on now.
    pub(super) fn position(&self) -> (String, String) {
        let loader = self.tab().map(|t| t.loader.clone()).unwrap_or_default();
        (self.target.clone(), loader)
    }

    /// What is known without asking the page, for a list.
    pub(super) fn summary(&mut self) -> (String, String, usize) {
        self.titles();
        let (url, title) = self
            .tab()
            .map(|t| (t.url.clone(), t.title.clone()))
            .unwrap_or_default();
        (url, title, self.state.tabs.len())
    }

    /// Every frame of the current tab, parents first.
    fn frames(&mut self, deadline: Instant) -> Result<Vec<Frame>> {
        let main = self.main()?;
        let mut frames: Vec<Frame> = Vec::new();
        let mut sessions = vec![(main.session, None)];
        let mut next = 0;
        while let Some((session, above)) = sessions.get(next).cloned() {
            next += 1;
            let tree = match self.on(&session, "Page.getFrameTree", json!({}), deadline) {
                Ok(tree) => tree,
                // A frame in another process can go away at any time.
                Err(e) if above.is_some() && !e.is::<DialogOpen>() => continue,
                Err(e) => return Err(e),
            };
            let mut stack = vec![(&tree["frameTree"], None::<usize>)];
            while let Some((branch, parent)) = stack.pop() {
                let own = &branch["frame"];
                let text = |name: &str| own[name].as_str().unwrap_or_default().to_owned();
                let parent = parent.or_else(|| {
                    let above: &String = above.as_ref()?;
                    let id = text("parentId");
                    frames
                        .iter()
                        .position(|f| f.id == id)
                        .or_else(|| frames.iter().position(|f| f.session == *above))
                });
                frames.push(Frame {
                    id: text("id"),
                    loader: text("loaderId"),
                    url: text("url"),
                    session: session.clone(),
                    parent,
                    owner: None,
                });
                let at = frames.len() - 1;
                for child in branch["childFrames"].as_array().into_iter().flatten().rev() {
                    stack.push((child, Some(at)));
                }
            }
            for (id, s) in &self.state.sessions {
                if s.parent.as_ref() == Some(&session) && !s.frame.is_empty() {
                    sessions.push((id.clone(), Some(session.clone())));
                }
            }
            ensure!(frames.len() <= 500, "the page has too many frames");
        }
        for i in 0..frames.len() {
            if let Some(parent) = frames[i].parent {
                let session = frames[parent].session.clone();
                let owner = self.on(
                    &session,
                    "DOM.getFrameOwner",
                    json!({"frameId": frames[i].id}),
                    deadline,
                );
                match owner {
                    Ok(owner) => frames[i].owner = owner["backendNodeId"].as_u64(),
                    Err(e) if e.is::<DialogOpen>() => return Err(e),
                    Err(_) => (),
                }
            }
        }
        Ok(frames)
    }

    /// Wait until a started navigation has its document and it can be used.
    /// False when that takes longer.
    fn settle(&mut self, deadline: Instant) -> Result<bool> {
        let mut usable = None::<Instant>;
        loop {
            if self.tab()?.dialog.is_some() {
                return Ok(true);
            }
            if !self.tab()?.pending {
                let soon = deadline.min(Instant::now() + Duration::from_secs(1));
                // The document can be replaced between creating a world and reading it.
                if let Ok((_, state, _)) = self.document(soon) {
                    // Scripts often draw the page after it is first usable.
                    // Give them a moment, not the whole time.
                    let since = *usable.get_or_insert_with(Instant::now);
                    if state == "complete"
                        || state != "loading" && since.elapsed() > Duration::from_secs(3)
                    {
                        return Ok(true);
                    }
                }
            }
            if Instant::now() >= deadline {
                return Ok(usable.is_some());
            }
            ensure!(
                matches!(self.child.try_wait(), Ok(None)),
                "the browser has ended"
            );
            self.pause(Duration::from_millis(25))?;
        }
    }

    /// Load an address in the current tab.
    fn arrive(&mut self, url: &str, deadline: Instant) -> Result<bool> {
        let shown = quote(url);
        let page = match self.page("Page.navigate", json!({"url": url}), deadline) {
            Ok(page) => page,
            // The old page asks whether to leave it, or the new one asks at once.
            Err(e) if e.is::<DialogOpen>() => return Ok(true),
            Err(_) if Instant::now() >= deadline => {
                bail!("{shown} did not answer within {} seconds", LOAD.as_secs())
            }
            Err(e) => return Err(e),
        };
        if let Some(reason) = page["errorText"].as_str() {
            // The network's own constants. Anything else stays out.
            let known = reason.starts_with("net::")
                && reason[5..]
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c == b'_' || c.is_ascii_digit());
            ensure!(
                reason != "net::ERR_ABORTED",
                "{shown} gave no page. It may be a download, which is blocked. See slc browser console and network"
            );
            bail!(
                "could not open {shown}: {}",
                if known {
                    reason
                } else {
                    "browser navigation failed"
                }
            );
        }
        ensure!(
            page["isDownload"] != true,
            "{shown} is a download, not a page"
        );
        self.settle(deadline)
    }

    pub(super) fn show(&mut self) -> Result<()> {
        let deadline = Instant::now() + ACTION;
        self.current(deadline)?;
        let target = self.target.clone();
        self.whole(
            "Target.activateTarget",
            json!({"targetId": target}),
            deadline,
        )?;
        Ok(())
    }

    /// Whether the browser runs and has a tab.
    pub(super) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
            && self.listen().is_ok()
            && !self.state.tabs.is_empty()
    }

    /// Whether the tab that commands act on is still there.
    pub(super) fn tab_open(&mut self) -> bool {
        self.alive() && self.tab().is_ok()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        // One that is killed leaves its folder of sockets behind.
        let deadline = Instant::now() + Duration::from_secs(3);
        let _ = self.whole("Browser.close", json!({}), deadline);
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
