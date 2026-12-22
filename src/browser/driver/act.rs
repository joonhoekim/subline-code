//! Find an element, act on it with the input a person would give, and say what
//! came of it. Quoted text in a message comes from the page.
use super::{
    ACTION, Browser, Frame, LOAD, keys,
    snapshot::{self, Lookup, Options, Snapshot, Tree, alike, quote},
    state::DialogOpen,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// How long an element may take to appear from below something, or to rest.
const PATIENCE: Duration = Duration::from_secs(2);
/// The longest side of a picture, in device pixels.
const SIDE: f64 = 16_000.0;

struct Node {
    frames: Vec<Frame>,
    frame: usize,
    id: u64,
    object: String,
    label: String,
    note: String,
}

/// What `get` reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Look {
    Text(Option<String>),
    Value(String),
    Attribute(String, String),
    Title,
}

/// Our own words, then text that belongs to the page.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(in crate::browser) struct Report {
    pub said: String,
    pub page: Option<String>,
}

struct Before {
    url: String,
    loader: String,
    tabs: Vec<String>,
    logged: u64,
}

fn element(v: &Value) -> String {
    let tag: String = v["tag"]
        .as_str()
        .unwrap_or("something")
        .chars()
        .filter(|&c| super::shown(c))
        .collect();
    let tag = if plain(&tag) { tag } else { quote(&tag) };
    match v["text"].as_str().filter(|s| !s.is_empty()) {
        Some(text) => format!("{tag} {}", quote(text)),
        None => tag,
    }
}

fn number(target: &str) -> Option<Result<u64>> {
    let rest = target.strip_prefix('@')?;
    Some(
        rest.strip_prefix('e')
            .and_then(|n| n.parse().ok())
            .context("expected a reference such as @e3 from slc browser snapshot"),
    )
}

/// A reference whose element is certain to be gone.
#[derive(Debug)]
struct Gone(String);
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Gone {}

/// Tags, IDs and classes are the page's words. Anything but a plain one is
/// quoted, and never becomes part of a command to run.
fn plain(tag: &str) -> bool {
    tag.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '#'))
}

/// Only trouble with the page itself. A dialog has its own answer.
fn dialog(e: &anyhow::Error) -> bool {
    e.is::<DialogOpen>()
}

impl Browser {
    fn node(&mut self, node: &Node, op: &str, args: &[Value], deadline: Instant) -> Result<Value> {
        let place = ("objectId", json!(node.object));
        let session = node.frames[node.frame].session.clone();
        Ok(self.script(&session, place, true, op, args, deadline)?["value"].take())
    }

    fn resolve(&mut self, frame: &Frame, id: u64, deadline: Instant) -> Result<String> {
        let context = self.world(frame, deadline)?;
        let node = self.on(
            &frame.session,
            "DOM.resolveNode",
            json!({"backendNodeId": id, "executionContextId": context, "objectGroup": "slc"}),
            deadline,
        )?;
        Ok(node["object"]["objectId"]
            .as_str()
            .context("missing page element")?
            .to_owned())
    }

    /// The element an earlier operation left behind in this frame.
    fn found(&mut self, frame: &Frame, deadline: Instant) -> Result<u64> {
        let context = self.world(frame, deadline)?;
        let place = ("executionContextId", json!(context));
        let first = self.script(&frame.session, place, false, "first", &[], deadline)?;
        let node = self.on(
            &frame.session,
            "DOM.describeNode",
            json!({"objectId": first["objectId"]}),
            deadline,
        )?;
        node["node"]["backendNodeId"]
            .as_u64()
            .context("the page changed while looking for the element")
    }

    fn find(&mut self, target: &str, deadline: Instant) -> Result<Node> {
        ensure!(target.len() <= 8192, "browser input too long");
        self.current(deadline)?;
        let frames = self.frames(deadline)?;
        if let Some(number) = number(target) {
            return self.referenced(number?, frames, deadline);
        }
        let mut invalid = false;
        for (i, frame) in frames.iter().enumerate() {
            let count = match self.ask(frame, "find", &[json!(target)], deadline) {
                Ok(count) => count,
                Err(e) if i == 0 || dialog(&e) => return Err(e),
                // Another frame can navigate at any time.
                Err(_) => continue,
            };
            if count.is_null() {
                invalid = true;
                break;
            }
            let count = count.as_u64().unwrap_or_default();
            if count == 0 {
                continue;
            }
            let id = self.found(frame, deadline)?;
            let object = self.resolve(frame, id, deadline)?;
            let mut note = String::new();
            if count > 1 {
                note = format!(" It was the first of {count} matches.");
            }
            if i > 0 {
                note += &format!(" It is in the frame {}.", quote(&frame.url));
            }
            return Ok(Node {
                frame: i,
                id,
                object,
                label: quote(target),
                note,
                frames,
            });
        }
        let similar = self.similar(target, deadline).unwrap_or_default();
        if invalid {
            bail!(
                "{} is not a CSS selector. Use one, or a reference such as @e3.{similar}",
                quote(target)
            );
        }
        bail!("no element matches {}.{similar}", quote(target))
    }

    fn similar(&mut self, target: &str, deadline: Instant) -> Result<String> {
        let all = self.entries(deadline)?;
        let mut like: Vec<_> = all.iter().filter(|e| alike(target, &e.name)).collect();
        let near = !like.is_empty();
        if !near {
            like = all.iter().collect();
        }
        if like.is_empty() {
            return Ok(" The page has nothing to use yet. Try slc browser wait".into());
        }
        let list: Vec<_> = like
            .iter()
            .take(6)
            .map(|e| format!("@e{} {} {}", e.number, e.role, quote(&e.name)))
            .collect();
        Ok(format!(
            "\n{}\n  {}",
            if near {
                "Similar names on the page:"
            } else {
                "The page has, among others:"
            },
            list.join("\n  ")
        ))
    }

    fn referenced(&mut self, number: u64, frames: Vec<Frame>, deadline: Instant) -> Result<Node> {
        const AGAIN: &str = "Nothing was done. Take a new snapshot";
        let known = match self.refs.get(number) {
            Lookup::Found(known) => known,
            Lookup::Stale => bail!(Gone(format!(
                "@e{number} belongs to a page that is gone. {AGAIN}"
            ))),
            Lookup::Unknown => {
                bail!("@e{number} is not from a snapshot of this browser. {AGAIN}")
            }
        };
        if known.tab != self.target {
            match self.state.tab(&known.tab) {
                Some(tab) => bail!(
                    "@e{number} belongs to tab {0}. Nothing was done. Switch with slc browser tab {0}",
                    tab.number
                ),
                None => bail!(Gone(format!(
                    "@e{number} belongs to a tab that has closed. {AGAIN}"
                ))),
            }
        }
        let label = format!("@e{number} {} {}", known.role, quote(&known.name));
        let gone = || Gone(format!("{label} is no longer on the page. {AGAIN}"));
        let frame = frames
            .iter()
            .position(|f| f.id == known.frame && f.loader == known.loader)
            .ok_or_else(gone)?;
        let at = frames[frame].clone();
        let object = match self.resolve(&at, known.node, deadline) {
            Ok(object) => object,
            Err(e) if dialog(&e) => return Err(e),
            Err(_) => bail!(gone()),
        };
        let node = Node {
            frames,
            frame,
            id: known.node,
            object,
            label: label.clone(),
            note: String::new(),
        };
        ensure!(
            self.node(&node, "connected", &[], deadline)? == true,
            gone()
        );
        // Pages reuse an element for something else, such as a row of a list.
        let same = |tree: Tree| {
            let now = tree.identity(tree.find(known.node)?);
            Some((now == (known.role.clone(), known.name.clone()), now))
        };
        let part = self.on(
            &at.session,
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId": known.node, "fetchRelatives": false}),
            deadline,
        );
        if part.is_ok_and(|t| same(Tree::new(t)).is_some_and(|(same, _)| same)) {
            return Ok(node);
        }
        // Without a name of its own an element goes by the text inside.
        let whole = self.on(
            &at.session,
            "Accessibility.getFullAXTree",
            json!({"frameId": at.id}),
            deadline,
        )?;
        match same(Tree::new(whole)) {
            Some((true, _)) => Ok(node),
            Some((_, (role, name))) => {
                bail!(Gone(format!(
                    "{label} is now {role} {}. {AGAIN}",
                    quote(&name)
                )))
            }
            None => bail!(gone()),
        }
    }

    // ---- reading ----

    fn trees(&mut self, frames: &[Frame], deadline: Instant) -> Result<Vec<Option<Tree>>> {
        let mut clickable = std::collections::HashMap::new();
        let mut seen: Vec<&str> = Vec::new();
        for frame in frames {
            if seen.contains(&frame.session.as_str()) {
                continue;
            }
            seen.push(&frame.session);
            let view = self.on(
                &frame.session,
                "DOMSnapshot.captureSnapshot",
                json!({"computedStyles": ["cursor"]}),
                deadline,
            );
            match view {
                Ok(view) => clickable.extend(snapshot::clickable(&view)),
                Err(e) if dialog(&e) => return Err(e),
                Err(_) => (),
            }
        }
        let mut trees = Vec::new();
        for (i, frame) in frames.iter().enumerate() {
            let tree = self.on(
                &frame.session,
                "Accessibility.getFullAXTree",
                json!({"frameId": frame.id}),
                deadline,
            );
            trees.push(match tree {
                Ok(tree) => {
                    let mut tree = Tree::new(tree);
                    tree.clickable = clickable.remove(&frame.id).unwrap_or_default();
                    Some(tree)
                }
                Err(e) if i == 0 || dialog(&e) => return Err(e),
                Err(_) => None,
            });
        }
        Ok(trees)
    }

    fn entries(&mut self, deadline: Instant) -> Result<Vec<snapshot::Entry>> {
        let frames = self.frames(deadline)?;
        let trees = self.trees(&frames, deadline)?;
        let options = Options {
            interactive: true,
            depth: None,
            addresses: false,
        };
        let mut view = Snapshot::new(&frames, &trees, &mut self.refs, options, &self.target);
        view.frame(0, 0);
        Ok(view.entries)
    }

    pub(in crate::browser) fn snapshot(
        &mut self,
        part: Option<&str>,
        interactive: bool,
        depth: Option<usize>,
        addresses: bool,
    ) -> Result<Report> {
        // A large page takes its time.
        let deadline = Instant::now() + ACTION * 2;
        let (url, title) = self.current(deadline)?;
        let root = part.map(|p| self.find(p, deadline)).transpose()?;
        let frames = match &root {
            Some(node) => node.frames.clone(),
            None => self.frames(deadline)?,
        };
        self.refs.keep(&self.target, &frames);
        let trees = self.trees(&frames, deadline)?;
        let start = match &root {
            None => None,
            Some(node) => {
                let at = trees[node.frame].as_ref().and_then(|t| t.find(node.id));
                Some((
                    node.frame,
                    at.with_context(|| format!("{} shows nothing to read", node.label))?,
                ))
            }
        };
        let options = Options {
            interactive,
            depth,
            addresses,
        };
        let mut view = Snapshot::new(&frames, &trees, &mut self.refs, options, &self.target);
        match start {
            None => view.frame(0, 0),
            Some((frame, at)) => view.node(frame, at, 0),
        }
        let mut said = String::new();
        if view.deeper > 0 {
            said = format!(
                "{} more lines below this depth. Use a larger --depth or snapshot a part.",
                view.deeper
            );
        } else if view.lines.is_empty() {
            said = if interactive {
                "Nothing to use was found. Try without --interactive, or slc browser screenshot."
            } else {
                "The page shows no text or controls. Try slc browser wait or slc browser screenshot."
            }
            .into();
        }
        let mut lines = vec![format!("page {} {}", quote(&url), quote(&title))];
        lines.append(&mut view.lines);
        Ok(Report {
            said,
            page: Some(lines.join("\n")),
        })
    }

    pub(in crate::browser) fn look(&mut self, look: &Look) -> Result<Report> {
        let deadline = Instant::now() + ACTION;
        let text = match look {
            Look::Title => self.current(deadline)?.1,
            Look::Text(None) => {
                self.current(deadline)?;
                let mut all = Vec::new();
                for (i, frame) in self.frames(deadline)?.iter().enumerate() {
                    match self.ask(frame, "text", &[], deadline) {
                        Ok(text) => all.push(text.as_str().unwrap_or_default().trim().to_owned()),
                        Err(e) if i == 0 || dialog(&e) => return Err(e),
                        Err(_) => (),
                    }
                }
                all.retain(|s| !s.is_empty());
                all.join("\n\n")
            }
            Look::Text(Some(target)) => {
                let node = self.find(target, deadline)?;
                let text = self.node(&node, "text", &[], deadline)?;
                text.as_str().unwrap_or_default().to_owned()
            }
            Look::Value(target) => {
                let node = self.find(target, deadline)?;
                let value = self.node(&node, "value", &[], deadline)?;
                if let Some(n) = value["password"].as_u64() {
                    return Ok(Report {
                        said: format!("A password of {n} characters, not shown"),
                        page: None,
                    });
                }
                value["value"]
                    .as_str()
                    .with_context(|| format!("{} has no value. Try get text", node.label))?
                    .to_owned()
            }
            Look::Attribute(target, name) => {
                let node = self.find(target, deadline)?;
                let value = self.node(&node, "attribute", &[json!(name)], deadline)?;
                value
                    .as_str()
                    .with_context(|| format!("{} has no attribute {}", node.label, quote(name)))?
                    .to_owned()
            }
        };
        Ok(Report {
            said: String::new(),
            page: Some(text),
        })
    }

    // ---- acting ----

    fn before(&mut self) -> Result<Before> {
        let url = self.url()?;
        let tab = self.tab()?;
        Ok(Before {
            url,
            loader: tab.loader.clone(),
            tabs: self.state.tabs.iter().map(|t| t.target.clone()).collect(),
            logged: self.state.logs.last(),
        })
    }

    /// Let the page react, then tell what changed around the action.
    fn after(&mut self, before: &Before, mut said: String) -> Result<String> {
        // Links and forms start their navigation in a task of their own.
        let soon = Instant::now() + Duration::from_millis(80);
        while self.tab().is_ok_and(|t| !t.pending && t.dialog.is_none()) && Instant::now() < soon {
            self.pause(Duration::from_millis(10))?;
        }
        let loaded = self.tab().is_err() || self.settle(Instant::now() + LOAD / 2)?;
        for tab in &self.state.tabs {
            if !before.tabs.contains(&tab.target) {
                said += &format!(
                    "\nTab {} opened: {}. Switch with slc browser tab {0}.",
                    tab.number,
                    quote(&tab.url)
                );
            }
        }
        let Ok(tab) = self.tab() else {
            said += "\nThe tab closed.";
            if !self.state.tabs.is_empty() {
                said += &format!(" Choose another with slc browser tab N\n{}", self.tabs());
            }
            return Ok(said);
        };
        if let Some(held) = self.held() {
            return Ok(said + "\n" + &held);
        }
        let new = tab.loader != before.loader;
        let target = tab.target.clone();
        let place = self.document(Instant::now() + ACTION);
        if let Ok((url, _, title)) = place
            && (new || url != before.url)
        {
            said += &format!("\nNow at {} {}", quote(&url), quote(&title));
            if new {
                said += ". References from before are gone.";
            }
        }
        if !loaded {
            said += "\nThe next page is still loading. Use slc browser wait --idle.";
        }
        let errors = self.state.logs.errors(&target, before.logged);
        if errors > 0 {
            said += &format!(
                "\n{errors} new console error{}. See slc browser console --errors.",
                if errors == 1 { "" } else { "s" }
            );
        }
        Ok(said)
    }

    /// Carry a point in a frame out to the page, with the size of its pixels.
    fn outward(
        &mut self,
        node: &Node,
        (mut x, mut y): (f64, f64),
        check: bool,
        deadline: Instant,
    ) -> Result<std::result::Result<(f64, f64, f64, f64), Value>> {
        let (mut wide, mut high) = (1.0, 1.0);
        let mut at = node.frame;
        while let Some(parent) = node.frames[at].parent {
            let id = node.frames[at].owner.context("the frame has gone")?;
            let outer = node.frames[parent].clone();
            let object = self.resolve(&outer, id, deadline)?;
            let place = ("objectId", json!(object));
            let args = [json!(x), json!(y), json!(check)];
            let point =
                self.script(&outer.session, place, true, "outer", &args, deadline)?["value"].take();
            let (Some(px), Some(py)) = (point["x"].as_f64(), point["y"].as_f64()) else {
                return Ok(Err(point));
            };
            (x, y) = (px, py);
            wide *= point["sx"].as_f64().unwrap_or(1.0);
            high *= point["sy"].as_f64().unwrap_or(1.0);
            at = parent;
        }
        Ok(Ok((x, y, wide, high)))
    }

    fn trouble(node: &Node, problem: &Value) -> String {
        let label = &node.label;
        if problem["gone"] == true {
            return format!("{label} left the page. Nothing was done. Take a new snapshot");
        }
        if problem["covered"].is_object() {
            let by = &problem["covered"];
            let part = by["tag"].as_str().filter(|t| plain(t)).unwrap_or_default();
            return format!(
                "{label} is covered by {}. Nothing was done. Close or move what covers it, for example after slc browser snapshot {part}",
                element(by)
            )
            .trim_end()
            .to_owned();
        }
        let why = problem["why"].as_str().unwrap_or("cannot be used");
        let by = if problem["by"].is_object() {
            format!(" because {} is hidden", element(&problem["by"]))
        } else {
            String::new()
        };
        format!("{label} {why}{by}. Nothing was done")
    }

    /// Where a press reaches the element, once it holds still.
    fn aim(&mut self, node: &Node, disabled: bool, deadline: Instant) -> Result<(f64, f64)> {
        let patience = deadline.min(Instant::now() + PATIENCE);
        let mut last = None::<(f64, f64)>;
        let mut revealed = false;
        loop {
            let point = self.node(node, "point", &[], deadline)?;
            let problem = if let (Some(x), Some(y)) = (point["x"].as_f64(), point["y"].as_f64()) {
                if point["disabled"] == true && !disabled {
                    json!({"why": "is disabled"})
                } else {
                    match self.outward(node, (x, y), true, deadline)? {
                        Ok((x, y, ..)) => {
                            if last.is_some_and(|(a, b)| (a - x).abs() < 0.5 && (b - y).abs() < 0.5)
                            {
                                return Ok((x, y));
                            }
                            last = Some((x, y));
                            json!({"why": "keeps moving"})
                        }
                        Err(problem) => {
                            // In view of its frame, which may itself be out of view.
                            if !std::mem::replace(&mut revealed, true) {
                                self.node(node, "reveal", &[], deadline)?;
                            }
                            last = None;
                            problem
                        }
                    }
                }
            } else {
                last = None;
                point
            };
            if problem["gone"] == true || Instant::now() >= patience {
                bail!(Self::trouble(node, &problem));
            }
            self.pause(Duration::from_millis(30))?;
        }
    }

    fn mouse(
        &mut self,
        kind: &str,
        (x, y): (f64, f64),
        rest: Value,
        deadline: Instant,
    ) -> Result<()> {
        let mut params = json!({"type": kind, "x": x, "y": y});
        if let (Value::Object(all), Value::Object(rest)) = (&mut params, rest) {
            all.extend(rest);
        }
        self.page("Input.dispatchMouseEvent", params, deadline)?;
        Ok(())
    }

    /// Whether the page moved on, so an operation on the old one could not finish.
    fn left(&self, before: &Before) -> bool {
        self.tab().map_or(true, |t| {
            t.pending || t.dialog.is_some() || t.loader != before.loader
        })
    }

    fn press_at(
        &mut self,
        node: &Node,
        button: &str,
        times: u32,
        before: &Before,
        deadline: Instant,
    ) -> Result<()> {
        let at = self.aim(node, false, deadline)?;
        self.mouse("mouseMoved", at, json!({}), deadline)?;
        // Moving there can open a menu above it, or replace the page.
        self.node(node, "arm", &[], deadline).with_context(|| {
            format!(
                "the page changed before the click on {}. Nothing was clicked",
                node.label
            )
        })?;
        let held = if button == "right" { 2 } else { 1 };
        let mut result = Ok(());
        'presses: for count in 1..=times {
            for (kind, buttons) in [("mousePressed", held), ("mouseReleased", 0)] {
                let how = json!({"button": button, "buttons": buttons, "clickCount": count});
                result = self.mouse(kind, at, how, deadline);
                if result.is_err() {
                    break 'presses;
                }
            }
        }
        let guard = self.node(node, "disarm", &[], deadline);
        if let Ok(guard) = &guard
            && guard["miss"].is_object()
        {
            bail!(
                "{} moved away before the click, which would have reached {}. It was held back and nothing was clicked. Take a new snapshot",
                node.label,
                element(&guard["miss"])
            );
        }
        // Something in another frame can slip in between, where nothing holds it back.
        ensure!(
            !guard.is_ok_and(|g| g["hit"] == false) || self.left(before),
            "the click was sent, but {} did not receive it. Something else may have. Take a new snapshot",
            node.label
        );
        match result {
            Err(e) if !self.left(before) => Err(e),
            _ => Ok(()),
        }
    }

    pub(in crate::browser) fn click(
        &mut self,
        target: &str,
        button: &str,
        times: u32,
    ) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        if self.node(&node, "files", &[], deadline)?.is_object()
            && self.node(&node, "describe", &[], deadline)?["tag"]
                .as_str()
                .is_some_and(|t| t.starts_with("input"))
        {
            bail!(
                "{} asks for files. Use slc browser upload {target} FILE",
                node.label
            );
        }
        self.press_at(&node, button, times, &before, deadline)?;
        self.after(&before, format!("Clicked {}.{}", node.label, node.note))
    }

    pub(in crate::browser) fn hover(&mut self, target: &str) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        let at = self.aim(&node, true, deadline)?;
        self.mouse("mouseMoved", at, json!({}), deadline)?;
        self.after(
            &before,
            format!("The pointer is over {}.{}", node.label, node.note),
        )
    }

    /// Give the element the keyboard. `replace` selects what it holds, None leaves the caret alone.
    fn focus(&mut self, node: &Node, replace: Option<bool>, deadline: Instant) -> Result<Value> {
        let patience = deadline.min(Instant::now() + PATIENCE);
        loop {
            let state = self.node(node, "focus", &[json!(replace)], deadline)?;
            if state.get("why").is_none() && state["gone"] != true {
                return Ok(state);
            }
            if state["gone"] == true || Instant::now() >= patience {
                bail!(Self::trouble(node, &state));
            }
            self.pause(Duration::from_millis(50))?;
        }
    }

    pub(in crate::browser) fn fill(&mut self, target: &str, text: &str) -> Result<String> {
        ensure!(text.len() <= 128 * 1024, "browser input too long");
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        let state = self.focus(&node, Some(true), deadline)?;
        match state["type"].as_str().unwrap_or_default() {
            "text" | "rich" => {
                if !text.is_empty() {
                    self.page("Input.insertText", json!({"text": text}), deadline)?;
                } else if state["empty"] != true {
                    self.stroke(&keys::parse("Delete")?.0, 0, deadline)?;
                }
            }
            "set" => {
                let taken = self.node(&node, "set", &[json!(text)], deadline)?;
                ensure!(
                    taken == true,
                    "{} is a {} field and did not take {}. Use the form its value has, such as 2030-01-31, 14:30 or #336699",
                    node.label,
                    state["input"].as_str().unwrap_or_default(),
                    quote(text)
                );
            }
            "select" => bail!(
                "{} is a list. Use slc browser select {target} OPTION",
                node.label
            ),
            "checkbox" | "radio" => bail!(
                "{} is checked or not. Use slc browser check or uncheck {target}",
                node.label
            ),
            "file" => bail!(
                "{} takes files. Use slc browser upload {target} FILE",
                node.label
            ),
            _ => bail!(
                "{} takes no text. Nothing was done. Choose a textbox from slc browser snapshot --interactive",
                node.label
            ),
        }
        let mut said = format!("Filled {}.{}", node.label, node.note);
        // The page may have shortened or formatted it.
        if let Ok(now) = self.node(&node, "value", &[], deadline) {
            let now = now["value"].as_str();
            if let Some(now) = now.filter(|v| v.trim_end() != text.trim_end()) {
                let now: String = now.chars().take(200).collect();
                said += &format!(" The page made it {}.", quote(&now));
            }
        }
        self.after(&before, said)
    }

    fn stroke(&mut self, key: &keys::Key, held: u32, deadline: Instant) -> Result<()> {
        let mut params = json!({
            "type": if key.text.is_some() { "keyDown" } else { "rawKeyDown" },
            "key": key.key,
            "code": key.code,
            "windowsVirtualKeyCode": key.number,
            "nativeVirtualKeyCode": key.number,
            "modifiers": held,
        });
        if let Some(text) = &key.text {
            params["text"] = json!(text);
            params["unmodifiedText"] = json!(text);
        }
        self.page("Input.dispatchKeyEvent", params.clone(), deadline)?;
        params["type"] = json!("keyUp");
        if let Some(params) = params.as_object_mut() {
            params.remove("text");
            params.remove("unmodifiedText");
        }
        self.page("Input.dispatchKeyEvent", params, deadline)?;
        Ok(())
    }

    fn holder(&mut self, deadline: Instant) -> Result<String> {
        for frame in self.frames(deadline)?.iter().rev() {
            if let Ok(el) = self.ask(frame, "focused", &[], deadline)
                && el.is_object()
                && !el["tag"].as_str().is_some_and(|t| t.starts_with("iframe"))
            {
                return Ok(element(&el));
            }
        }
        Ok("the page".into())
    }

    pub(in crate::browser) fn type_text(
        &mut self,
        target: Option<&str>,
        text: &str,
    ) -> Result<String> {
        ensure!(
            text.chars().count() <= 2000,
            "type sends one key at a time, up to 2000 characters. Use fill for more"
        );
        let deadline = Instant::now() + ACTION * 2;
        let before = self.before()?;
        let (into, note) = match target {
            Some(target) => {
                let node = self.find(target, deadline)?;
                let state = self.focus(&node, Some(false), deadline)?;
                ensure!(
                    state["type"] != "set",
                    "{} takes a whole value. Use slc browser fill {target} VALUE",
                    node.label
                );
                (node.label, node.note)
            }
            None => (self.holder(deadline)?, String::new()),
        };
        let total = text.chars().count();
        for (i, c) in text.chars().enumerate() {
            let sent = match keys::typed(c) {
                Some((key, shift)) => {
                    self.stroke(&key, if shift { keys::SHIFT } else { 0 }, deadline)
                }
                None => self
                    .page("Input.insertText", json!({"text": c.to_string()}), deadline)
                    .map(drop),
            };
            // What follows was meant for the page that was there.
            if self.left(&before) {
                let said = format!("Typed {} of {total} characters into {into}.", i + 1);
                return self.after(&before, said);
            }
            sent?;
        }
        self.after(
            &before,
            format!("Typed {total} characters into {into}.{note}"),
        )
    }

    pub(in crate::browser) fn press(
        &mut self,
        chord: &str,
        target: Option<&str>,
    ) -> Result<String> {
        let (key, held) = keys::parse(chord)?;
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let into = match target {
            Some(target) => {
                let node = self.find(target, deadline)?;
                self.focus(&node, None, deadline)?;
                format!("{}.{}", node.label, node.note)
            }
            None => format!("{}.", self.holder(deadline)?),
        };
        if let Err(e) = self.stroke(&key, held, deadline)
            && !self.left(&before)
        {
            return Err(e);
        }
        self.after(&before, format!("Pressed {chord} in {into}"))
    }

    pub(in crate::browser) fn select(&mut self, target: &str, wanted: &[String]) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        let result = self.node(&node, "select", &[json!(wanted)], deadline)?;
        ensure!(
            result["other"] != true,
            "{} is not a plain list. Click it, take a snapshot and click the option",
            node.label
        );
        ensure!(
            result["single"] != true,
            "{} takes one option. Nothing was done",
            node.label
        );
        ensure!(result.get("why").is_none(), Self::trouble(&node, &result));
        let names = |v: &Value| {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(quote)
                .collect::<Vec<_>>()
                .join(", ")
        };
        if result["missing"].is_array() {
            bail!(
                "{} has no option {}. Nothing was done. It offers {}",
                node.label,
                names(&result["missing"]),
                names(&result["options"])
            );
        }
        let said = format!(
            "{} {} in {}.{}",
            if result["changed"] == true {
                "Selected"
            } else {
                "Already selected"
            },
            names(&result["chosen"]),
            node.label,
            node.note
        );
        self.after(&before, said)
    }

    pub(in crate::browser) fn check(&mut self, target: &str, on: bool) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        let word = if on { "checked" } else { "not checked" };
        let state = self.node(&node, "checked", &[], deadline)?;
        ensure!(
            !state.is_null(),
            "{} cannot be checked. Nothing was done. Use click",
            node.label
        );
        if state == on {
            return Ok(format!("{} is already {word}.", node.label));
        }
        ensure!(
            on || self.node(&node, "radio", &[], deadline)? != true,
            "{} is one of several choices. Check another one instead",
            node.label
        );
        self.press_at(&node, "left", 1, &before, deadline)?;
        while !self.left(&before) {
            match self.node(&node, "checked", &[], deadline) {
                Ok(state) if state == on => break,
                Ok(_) if Instant::now() < deadline => self.pause(Duration::from_millis(30))?,
                Ok(_) => bail!(
                    "{} was clicked but is still not {word}. Take a new snapshot",
                    node.label
                ),
                Err(_) => break,
            }
        }
        self.after(&before, format!("{} is {word}.{}", node.label, node.note))
    }

    pub(in crate::browser) fn upload(&mut self, target: &str, files: &[String]) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = self.find(target, deadline)?;
        let frame = node.frames[node.frame].clone();
        let input = self.node(&node, "files", &[], deadline)?;
        let (session, id) = if input.is_object() {
            ensure!(input["disabled"] != true, "{} is disabled", node.label);
            ensure!(
                files.len() == 1 || input["multiple"] == true,
                "{} takes one file. Nothing was done",
                node.label
            );
            (frame.session.clone(), self.found(&frame, deadline)?)
        } else {
            // A button that asks for files with a dialog of the system.
            let catch = |on| json!({"enabled": on});
            const CATCH: &str = "Page.setInterceptFileChooserDialog";
            self.on(&frame.session, CATCH, catch(true), deadline)?;
            self.state.chooser = None;
            let pressed = self.press_at(&node, "left", 1, &before, deadline);
            while pressed.is_ok()
                && self.state.chooser.is_none()
                && !self.left(&before)
                && Instant::now() < deadline
            {
                self.pause(Duration::from_millis(30))?;
            }
            let soon = Instant::now() + Duration::from_secs(1);
            let _ = self.on(&frame.session, CATCH, catch(false), soon);
            pressed?;
            self.state
                .chooser
                .take()
                .with_context(|| format!("{} was clicked and did not ask for a file", node.label))?
        };
        self.on(
            &session,
            "DOM.setFileInputFiles",
            json!({"files": files, "backendNodeId": id}),
            Instant::now() + ACTION,
        )?;
        let count = files.len();
        self.after(
            &before,
            format!(
                "Gave {count} file{} to {}.{}",
                if count == 1 { "" } else { "s" },
                node.label,
                node.note
            ),
        )
    }

    pub(in crate::browser) fn drag(&mut self, from: &str, to: &str) -> Result<String> {
        let deadline = Instant::now() + ACTION * 2;
        let before = self.before()?;
        let source = self.find(from, deadline)?;
        let goal = self.find(to, deadline)?;
        self.aim(&source, false, deadline)?;
        let end = self.aim(&goal, true, deadline)?;
        let start = self.aim(&source, false, deadline)?;
        // Reaching one may have scrolled the other away.
        ensure!(
            self.aim(&goal, true, deadline)? == end && self.aim(&source, false, deadline)? == start,
            "{} and {} are not visible at the same time. Nothing was done. Use a larger slc browser viewport",
            source.label,
            goal.label
        );
        self.page(
            "Input.setInterceptDrags",
            json!({"enabled": true}),
            deadline,
        )?;
        self.state.drag = None;
        let result = self.carry(&source, start, end, deadline);
        let soon = Instant::now() + Duration::from_secs(1);
        let _ = self.page("Input.setInterceptDrags", json!({"enabled": false}), soon);
        if let Err(e) = result
            && !self.left(&before)
        {
            return Err(e);
        }
        self.after(
            &before,
            format!("Dragged {} to {}.", source.label, goal.label),
        )
    }

    fn carry(
        &mut self,
        source: &Node,
        start: (f64, f64),
        end: (f64, f64),
        deadline: Instant,
    ) -> Result<()> {
        self.mouse("mouseMoved", start, json!({}), deadline)?;
        self.node(source, "arm", &[], deadline)?;
        let held = json!({"button": "left", "buttons": 1, "clickCount": 1});
        self.mouse("mousePressed", start, held.clone(), deadline)?;
        let steps = 12;
        for i in 1..=steps {
            let part = f64::from(i) / f64::from(steps);
            let at = (
                start.0 + (end.0 - start.0) * part,
                start.1 + (end.1 - start.1) * part,
            );
            // Once the page has started a drag of its own, moves are drag events.
            if self.state.drag.is_none() {
                self.mouse("mouseMoved", at, held.clone(), deadline)?;
                self.pause(Duration::from_millis(5))?;
            }
        }
        if let Some(data) = self.state.drag.take() {
            for kind in ["dragEnter", "dragOver", "drop"] {
                self.page(
                    "Input.dispatchDragEvent",
                    json!({"type": kind, "x": end.0, "y": end.1, "data": data}),
                    deadline,
                )?;
            }
        }
        let up = json!({"button": "left", "buttons": 0, "clickCount": 1});
        self.mouse("mouseReleased", end, up, deadline)?;
        let guard = self.node(source, "disarm", &[], deadline)?;
        ensure!(
            !guard["miss"].is_object(),
            "{} moved away before the drag. Nothing was dragged. Take a new snapshot",
            source.label
        );
        Ok(())
    }

    pub(in crate::browser) fn scroll(
        &mut self,
        target: Option<&str>,
        by: Option<(f64, f64)>,
    ) -> Result<String> {
        let deadline = Instant::now() + ACTION;
        let before = self.before()?;
        let node = target.map(|t| self.find(t, deadline)).transpose()?;
        let Some((dx, dy)) = by else {
            let node = node.context("expected an element or a direction")?;
            let state = self.node(&node, "reveal", &[], deadline)?;
            ensure!(
                state.get("why").is_none() && state["gone"] != true,
                Self::trouble(&node, &state)
            );
            return self.after(&before, format!("{} is in view.{}", node.label, node.note));
        };
        let node = match node {
            Some(node) => node,
            None => {
                let main = self.main()?;
                let page = self.ask(&main, "page", &[], deadline)?;
                let half = |i: usize| json!(page["seen"][i].as_f64().unwrap_or(2.0) / 2.0);
                self.ask(&main, "under", &[half(0), half(1)], deadline)?;
                let id = self.found(&main, deadline)?;
                let object = self.resolve(&main, id, deadline)?;
                Node {
                    frames: vec![main],
                    frame: 0,
                    id,
                    object,
                    label: "the page".into(),
                    note: String::new(),
                }
            }
        };
        let at = self.aim(&node, true, deadline)?;
        let sideways = json!(dx != 0.0);
        let read = |b: &mut Self| -> Result<(f64, f64)> {
            let v = b.node(&node, "scrolled", std::slice::from_ref(&sideways), deadline)?;
            Ok((
                v[0].as_f64().unwrap_or_default(),
                v[1].as_f64().unwrap_or_default(),
            ))
        };
        let from = read(self)?.0;
        self.mouse(
            "mouseWheel",
            at,
            json!({"deltaX": dx, "deltaY": dy}),
            deadline,
        )?;
        // The page glides to its place. Two equal readings away from the start end it.
        let patience = Instant::now() + Duration::from_secs(1);
        let mut last = read(self)?;
        loop {
            self.pause(Duration::from_millis(60))?;
            let now = read(self)?;
            if Instant::now() >= patience || (now == last && now.0 != from) {
                last = now;
                break;
            }
            last = now;
        }
        let said = if last.0 == from {
            format!(
                "Nothing scrolled. {} is at {from:.0} of {:.0}.",
                node.label, last.1
            )
        } else {
            format!(
                "Scrolled {} to {:.0} of {:.0}.{}",
                node.label, last.0, last.1, node.note
            )
        };
        self.after(&before, said)
    }

    // ---- waiting ----

    /// Whether what a command waits for is there, and what is there instead.
    pub(in crate::browser) fn reached(
        &mut self,
        wait: &super::super::Wait,
    ) -> Result<(bool, String)> {
        use super::super::Wait;
        let deadline = Instant::now() + ACTION;
        self.ready()?;
        // Between two documents there is nothing to look at.
        if self.tab()?.pending {
            return Ok((false, "The page is still loading".into()));
        }
        let place = match self.document(deadline) {
            Ok((url, state, title)) => (url, state, title),
            Err(e) if dialog(&e) => return Err(e),
            Err(_) => return Ok((false, "The page is still loading".into())),
        };
        if place.0.starts_with("chrome-error:") {
            self.current(deadline)?;
        }
        ensure!(
            super::browser_origin(&place.0, self.local_only).is_ok() || place.0 == "about:blank",
            "the page is outside what this browser may use"
        );
        let here = format!("The page is {} {}", quote(&place.0), quote(&place.2));
        let ask = |b: &mut Self, op: &str, args: &[Value]| -> Result<Vec<(Frame, Value)>> {
            let mut all = Vec::new();
            for frame in b.frames(deadline)? {
                match b.ask(&frame, op, args, deadline) {
                    Ok(v) => all.push((frame, v)),
                    Err(e) if dialog(&e) => return Err(e),
                    Err(_) => (),
                }
            }
            Ok(all)
        };
        Ok(match wait {
            Wait::Text(text, there) => {
                let found = ask(self, "holds", &[json!(text)])?
                    .iter()
                    .any(|(_, v)| *v == true);
                (found == *there, here)
            }
            Wait::Selector(target, there) => {
                if number(target).is_some() {
                    match self.find(target, deadline) {
                        Ok(node) => {
                            let shown = self.node(&node, "shown", &[], deadline)? == true;
                            (
                                shown == *there,
                                format!("{here}. {} is there but not visible", node.label),
                            )
                        }
                        Err(e) if e.is::<Gone>() && !*there => (true, here),
                        Err(e) => return Err(e),
                    }
                } else {
                    let mut count = 0;
                    let mut shown = false;
                    for (frame, found) in ask(self, "find", &[json!(target)])? {
                        ensure!(!found.is_null(), "{} is not a CSS selector", quote(target));
                        if found.as_u64() > Some(0) {
                            count += found.as_u64().unwrap_or_default();
                            shown |= self
                                .ask(&frame, "anyShown", &[], deadline)
                                .is_ok_and(|v| v == true);
                        }
                    }
                    let state = match count {
                        0 => format!("{here}. Nothing matches {}", quote(target)),
                        n => format!(
                            "{here}. {n} elements match {}, {}",
                            quote(target),
                            if shown { "visible" } else { "none visible" }
                        ),
                    };
                    (shown == *there, state)
                }
            }
            Wait::Url(part) => (matches(part, &place.0), here),
            Wait::Idle => {
                let target = self.target.clone();
                let tab = self.tab()?;
                let quiet =
                    tab.requests() == 0 && tab.quiet.elapsed() >= Duration::from_millis(500);
                let mut state = here;
                let waiting = self.state.logs.waiting(&target);
                if !waiting.is_empty() {
                    state += &format!(". Unfinished requests:\n  {}", waiting.join("\n  "));
                }
                (quiet && place.1 == "complete", state)
            }
        })
    }

    // ---- moving around ----

    pub(in crate::browser) fn open(&mut self, url: &str) -> Result<String> {
        super::browser_origin(url, self.local_only)?;
        self.listen()?;
        let tab = self.tab()?;
        if tab.dialog.is_some() {
            self.ready()?;
        }
        let loaded = self.arrive(url, Instant::now() + LOAD)?;
        self.place(loaded)
    }

    /// Where the tab is after a move. A page that asks at once has arrived too.
    pub(in crate::browser) fn place(&mut self, loaded: bool) -> Result<String> {
        self.listen()?;
        if let Some(held) = self.held().filter(|_| {
            self.tab()
                .is_ok_and(|t| t.dialog.as_ref().is_some_and(|d| d.kind != "beforeunload"))
        }) {
            let url = self.tab()?.url.clone();
            super::browser_origin(&url, self.local_only)?;
            return Ok(format!("{}\n{held}", quote(&url)));
        }
        let (url, title) = self.current(Instant::now() + ACTION)?;
        Ok(format!(
            "{} {}{}",
            quote(&url),
            quote(&title),
            if loaded {
                ""
            } else {
                "\nStill loading. Use slc browser wait --idle"
            }
        ))
    }

    /// Back by -1, forward by 1, the same page again by 0.
    pub(in crate::browser) fn travel(&mut self, by: i64) -> Result<String> {
        let deadline = Instant::now() + LOAD;
        self.listen()?;
        if self.tab()?.dialog.is_some() {
            self.ready()?;
        }
        let moves = self.tab()?.moves;
        if by == 0 {
            self.page("Page.reload", json!({}), deadline)?;
        } else {
            let history = self.page("Page.getNavigationHistory", json!({}), deadline)?;
            let at = history["currentIndex"].as_i64().unwrap_or_default() + by;
            let entry = usize::try_from(at)
                .ok()
                .and_then(|i| history["entries"].get(i))
                .filter(|e| e["url"] != "about:blank");
            let Some(entry) = entry else {
                bail!(
                    "there is no page to go {} to",
                    if by < 0 { "back" } else { "forward" }
                );
            };
            super::browser_origin(entry["url"].as_str().unwrap_or_default(), self.local_only)?;
            let id = entry["id"].clone();
            self.page(
                "Page.navigateToHistoryEntry",
                json!({"entryId": id}),
                deadline,
            )?;
        }
        while self.tab()?.moves == moves && self.tab()?.dialog.is_none() {
            ensure!(Instant::now() < deadline, "the page did not answer");
            self.pause(Duration::from_millis(25))?;
        }
        let loaded = self.settle(deadline)?;
        self.place(loaded)
    }

    pub(in crate::browser) fn tabs(&self) -> String {
        self.state
            .tabs
            .iter()
            .map(|t| {
                format!(
                    "{} {} {} {}",
                    if t.target == self.target { "*" } else { " " },
                    t.number,
                    quote(&t.url),
                    quote(&t.title)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn numbered(&self, number: u64) -> Result<String> {
        self.state
            .tabs
            .iter()
            .find(|t| t.number == number)
            .map(|t| t.target.clone())
            .with_context(|| format!("there is no tab {number}\n{}", self.tabs()))
    }

    pub(in crate::browser) fn switch(&mut self, number: u64) -> Result<String> {
        self.listen()?;
        self.target = self.numbered(number)?;
        self.place(true)
    }

    pub(in crate::browser) fn new_tab(&mut self, url: &str) -> Result<String> {
        super::browser_origin(url, self.local_only)?;
        ensure!(
            self.state.tabs.len() < 20,
            "20 tabs are open. Close one with slc browser tab close N"
        );
        let deadline = Instant::now() + LOAD;
        self.target = self.create(deadline)?;
        let loaded = self.arrive(url, deadline)?;
        self.place(loaded)
    }

    pub(in crate::browser) fn close_tab(&mut self, number: Option<u64>) -> Result<String> {
        self.listen()?;
        let target = match number {
            Some(number) => self.numbered(number)?,
            None => self.tab()?.target.clone(),
        };
        ensure!(
            self.state.tabs.len() > 1,
            "this is the last tab. End the browser with slc browser close"
        );
        let deadline = Instant::now() + ACTION;
        self.whole("Target.closeTarget", json!({"targetId": target}), deadline)?;
        while self.state.tab(&target).is_some() {
            ensure!(Instant::now() < deadline, "the tab did not close");
            self.pause(Duration::from_millis(20))?;
        }
        if target == self.target
            && let Some(last) = self.state.tabs.last()
        {
            self.target = last.target.clone();
        }
        Ok(self.tabs())
    }

    pub(in crate::browser) fn dialog(
        &mut self,
        answer: Option<(bool, Option<String>)>,
    ) -> Result<String> {
        self.listen()?;
        let open = self.tab()?.dialog.clone();
        let Some(open) = open else {
            return match answer {
                None => Ok("No dialog is open.".into()),
                Some(_) => bail!("no dialog is open. It may have been answered"),
            };
        };
        let what = format!("{} {}", open.kind, quote(&open.message));
        let Some((accept, text)) = answer else {
            return Ok(what);
        };
        ensure!(
            text.is_none() || open.kind == "prompt",
            "{what} takes no text. Use slc browser dialog accept"
        );
        let deadline = Instant::now() + ACTION;
        let before = Before {
            url: self.tab()?.url.clone(),
            loader: self.tab()?.loader.clone(),
            tabs: self.state.tabs.iter().map(|t| t.target.clone()).collect(),
            logged: self.state.logs.last(),
        };
        let mut params = json!({"accept": accept});
        if let Some(text) = text {
            params["promptText"] = json!(text);
        }
        self.page("Page.handleJavaScriptDialog", params, deadline)?;
        // The page can ask again at once, with an event of its own.
        if let Some(target) = Some(self.target.clone())
            && let Some(tab) = self.state.tabs.iter_mut().find(|t| t.target == target)
            && tab
                .dialog
                .as_ref()
                .is_some_and(|d| d.message == open.message)
        {
            tab.dialog = None;
        }
        self.after(
            &before,
            format!("{} {what}.", if accept { "Accepted" } else { "Dismissed" }),
        )
    }

    // ---- pictures and logs ----

    pub(in crate::browser) fn screenshot(
        &mut self,
        target: Option<&str>,
        full: bool,
    ) -> Result<Vec<u8>> {
        let deadline = Instant::now() + ACTION * 2;
        let before = self.current(deadline)?.0;
        let loader = self.tab()?.loader.clone();
        let mut params = json!({"format": "png"});
        if full || target.is_some() {
            let main = self.main()?;
            let page = self.ask(&main, "page", &[], deadline)?;
            let of = |name: &str| page[name].as_f64().unwrap_or_default();
            let mut clip = (0.0, 0.0, of("width"), of("height"));
            if let Some(target) = target {
                let node = self.find(target, deadline)?;
                let own = self.node(&node, "box", &[], deadline)?;
                let side = |name: &str| own[name].as_f64();
                let (Some(x), Some(y), Some(w), Some(h)) =
                    (side("x"), side("y"), side("width"), side("height"))
                else {
                    bail!(Self::trouble(&node, &own));
                };
                let (x, y, sx, sy) = match self.outward(&node, (x, y), false, deadline)? {
                    Ok(place) => place,
                    Err(problem) => bail!(Self::trouble(&node, &problem)),
                };
                clip = (x + of("left"), y + of("top"), w * sx, h * sy);
            }
            let longest = clip.2.max(clip.3) * of("scale");
            ensure!(
                longest <= SIDE,
                "the picture would be {longest:.0} pixels long, more than {SIDE:.0}. Take an element, or scroll and take the visible page"
            );
            params["captureBeyondViewport"] = json!(true);
            params["clip"] = json!({
                "x": clip.0, "y": clip.1,
                "width": clip.2.max(1.0), "height": clip.3.max(1.0), "scale": 1,
            });
        }
        let image = self.page("Page.captureScreenshot", params, deadline)?;
        ensure!(
            loader == self.tab()?.loader
                && super::browser_origin(&before, false)?
                    == super::browser_origin(&self.current(deadline)?.0, false)?,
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

    pub(in crate::browser) fn console(
        &mut self,
        errors: bool,
        after: u64,
        limit: usize,
        clear: bool,
    ) -> Result<super::logs::Page> {
        self.listen()?;
        let page = self.state.logs.console(&self.target, errors, after, limit);
        if clear {
            self.state.logs.clear_console(&self.target);
        }
        Ok(page)
    }

    pub(in crate::browser) fn network(
        &mut self,
        failed: bool,
        after: u64,
        limit: usize,
        clear: bool,
    ) -> Result<super::logs::Page> {
        self.listen()?;
        let page = self.state.logs.network(&self.target, failed, after, limit);
        if clear {
            self.state.logs.clear_network(&self.target);
        }
        Ok(page)
    }

    pub(in crate::browser) fn request(&mut self, number: u64, credentials: bool) -> Result<Report> {
        self.listen()?;
        let request = self.state.logs.request(number).with_context(|| {
            format!("no request #{number}. It may have made room for newer ones. See slc browser network")
        })?;
        Ok(Report {
            said: String::new(),
            page: Some(request.details(credentials)),
        })
    }

    /// The bytes a request received.
    pub(in crate::browser) fn body(&mut self, number: u64) -> Result<Vec<u8>> {
        self.listen()?;
        let request = self
            .state
            .logs
            .request(number)
            .with_context(|| format!("no request #{number}. See slc browser network"))?;
        let (session, id) = (request.session.clone(), request.id.clone());
        let deadline = Instant::now() + ACTION;
        let body = self
            .on(
                &session,
                "Network.getResponseBody",
                json!({"requestId": id}),
                deadline,
            )
            .with_context(|| {
                format!("the body of #{number} is not there. The browser keeps bodies up to 8 MB until the page is left")
            })?;
        let text = body["body"].as_str().unwrap_or_default();
        Ok(if body["base64Encoded"] == true {
            STANDARD.decode(text)?
        } else {
            text.as_bytes().to_vec()
        })
    }
}

/// A part of the address, or a pattern for all of it with `*`.
fn matches(pattern: &str, url: &str) -> bool {
    if !pattern.contains('*') {
        return url.contains(pattern);
    }
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = url.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<_> = parts.collect();
    let (last, middle) = parts.split_last().unwrap_or((&"", &[]));
    for part in middle {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_match_a_part_or_a_pattern() {
        let url = "http://localhost:3000/users/7?tab=a";
        for yes in [
            "/users/",
            "http*users*a",
            "*tab=a",
            "http://localhost:3000/*",
        ] {
            assert!(matches(yes, url), "{yes}");
        }
        for no in ["/orders", "*users", "users*", "http*zz*a"] {
            assert!(!matches(no, url), "{no}");
        }
    }

    #[test]
    fn only_whole_references_are_references() {
        assert_eq!(number("@e12").unwrap().unwrap(), 12);
        assert!(number("@e").unwrap().is_err());
        assert!(number("@12").unwrap().is_err());
        assert!(number("#e12").is_none());
    }
}
