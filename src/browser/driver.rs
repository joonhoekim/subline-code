#![doc = include_str!("driver/README.md")]
mod pipe;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use pipe::Pipe;
use serde_json::{Value, json};
use std::{
    env,
    fs::Permissions,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_core::browser_origin;
use tempfile::TempDir;

const ACTION: Duration = Duration::from_secs(5);

pub(super) struct Browser {
    pipe: Pipe,
    child: Child,
    _profile: TempDir,
    target: String,
    session: String,
    frame: String,
    local_only: bool,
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
        cmd.arg("--headless");
    }
    Pipe::spawn(&mut cmd).context("cannot launch Chrome or Chromium")
}

impl Browser {
    pub(super) fn launch(url: &str, dir: &Path, local_only: bool) -> Result<Self> {
        Self::open(
            url,
            env::var_os("SUBLINE_CODE_BROWSER_HEADLESS").is_some_and(|v| v == "1"),
            dir,
            local_only,
        )
    }

    fn open(url: &str, headless: bool, dir: &Path, local_only: bool) -> Result<Self> {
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
            target: String::new(),
            session: String::new(),
            frame: String::new(),
            local_only,
        };
        let deadline = Instant::now() + Duration::from_secs(12);
        let created = browser.pipe.call(
            None,
            "Target.createTarget",
            json!({"url": "about:blank"}),
            deadline,
        )?;
        browser.target = created["targetId"]
            .as_str()
            .context("missing browser target")?
            .to_owned();
        let attached = browser.pipe.call(
            None,
            "Target.attachToTarget",
            json!({"targetId": browser.target, "flatten": true}),
            deadline,
        )?;
        browser.session = attached["sessionId"]
            .as_str()
            .context("missing browser session")?
            .to_owned();
        let page = browser.page("Page.navigate", json!({"url": url}), deadline)?;
        ensure!(
            page.get("errorText").is_none() && page["isDownload"] != true,
            "browser navigation failed"
        );
        browser.frame = page["frameId"]
            .as_str()
            .context("missing browser frame")?
            .to_owned();
        // Navigation can replace the initial blank document between creating
        // an isolated world and reading it. Retry only this read on the same tab.
        loop {
            match browser.document(deadline) {
                Ok((_, current, ready)) if current != "about:blank" => {
                    browser_origin(&current, local_only)?;
                    if ready {
                        return Ok(browser);
                    }
                }
                Ok(_) => (),
                Err(e) if Instant::now() >= deadline || !browser.alive() => return Err(e),
                Err(_) => (),
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn page(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        self.pipe
            .call(Some(&self.session), method, params, deadline)
    }

    // The page cannot override DOM accessors in our isolated world. Pass all
    // caller data as values. Never build executable source from selectors or text.
    fn call(
        &mut self,
        context: u64,
        function: &'static str,
        args: Value,
        deadline: Instant,
    ) -> Result<Value> {
        let mut result = self.page(
            "Runtime.callFunctionOn",
            json!({
                "executionContextId": context,
                "functionDeclaration": function,
                "arguments": args,
                "returnByValue": true,
            }),
            deadline,
        )?;
        ensure!(
            result.get("exceptionDetails").is_none(),
            "browser page operation failed"
        );
        Ok(result["result"]["value"].take())
    }

    fn document(&mut self, deadline: Instant) -> Result<(u64, String, bool)> {
        let world = self.page(
            "Page.createIsolatedWorld",
            json!({
                "frameId": self.frame, "worldName": "slc"
            }),
            deadline,
        )?;
        let context = world["executionContextId"]
            .as_u64()
            .context("missing page context")?;
        let info = self.call(
            context,
            "function() { return [location.href, document.readyState !== 'loading'] }",
            json!([]),
            deadline,
        )?;
        let url = info[0].as_str().context("missing page URL")?;
        Ok((context, url.to_owned(), info[1] == true))
    }

    fn current(&mut self, deadline: Instant) -> Result<(u64, String)> {
        let (context, url, _) = self.document(deadline)?;
        browser_origin(&url, self.local_only)?;
        Ok((context, url))
    }

    pub(super) fn url(&mut self) -> Result<String> {
        Ok(self.current(Instant::now() + ACTION)?.1)
    }

    fn interact(&mut self, selector: &str, value: Option<&str>) -> Result<()> {
        ensure!(
            selector.len() <= 8192 && value.is_none_or(|s| s.len() <= 128 * 1024),
            "browser input too long"
        );
        let deadline = Instant::now() + ACTION;
        let (context, url) = self.current(deadline)?;
        let result = self.call(
            context,
            r#"
            function(expected, selector, value) {
                if (location.href !== expected) return false;
                const node = document.querySelector(selector);
                if (!(node instanceof HTMLElement) || node.matches(':disabled')) return false;
                if (value === null) {
                    node.click();
                } else {
                    if (!(node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement)
                        || node.readOnly || node.type === 'file') return false;
                    node.value = value;
                    node.dispatchEvent(new Event('input', {bubbles: true}));
                    node.dispatchEvent(new Event('change', {bubbles: true}));
                }
                return true;
            }
        "#,
            json!([{"value":url}, {"value":selector}, {"value":value}]),
            deadline,
        )?;
        ensure!(
            result == true,
            "no matching enabled element for browser action"
        );
        Ok(())
    }

    pub(super) fn fill(&mut self, selector: &str, value: &str) -> Result<()> {
        self.interact(selector, Some(value))
    }

    pub(super) fn click(&mut self, selector: &str) -> Result<()> {
        self.interact(selector, None)
    }

    pub(super) fn show(&mut self) -> Result<()> {
        let deadline = Instant::now() + ACTION;
        self.current(deadline)?;
        self.pipe.call(
            None,
            "Target.activateTarget",
            json!({"targetId":self.target}),
            deadline,
        )?;
        Ok(())
    }

    pub(super) fn screenshot(&mut self) -> Result<Vec<u8>> {
        let deadline = Instant::now() + ACTION;
        let before = self.current(deadline)?;
        let image = self.page("Page.captureScreenshot", json!({"format":"png"}), deadline)?;
        ensure!(
            before == self.current(deadline)?,
            "page changed during screenshot"
        );
        let data = image["data"].as_str().context("missing screenshot")?;
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| anyhow::anyhow!("invalid screenshot"))?;
        ensure!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "invalid PNG screenshot"
        );
        Ok(bytes)
    }

    pub(super) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
            && self
                .pipe
                .call(
                    None,
                    "Target.getTargetInfo",
                    json!({"targetId":self.target}),
                    Instant::now() + Duration::from_secs(1),
                )
                .is_ok_and(|v| v["targetInfo"]["targetId"] == self.target)
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(750);
        let _ = self.pipe.call(None, "Browser.close", json!({}), deadline);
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
