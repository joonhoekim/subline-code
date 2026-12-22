//! What the browser's events say about its tabs. Nothing here waits. Requests
//! an event calls for go to the outbox.
use super::logs::Logs;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    time::Instant,
};

/// The page waits for an answer to a dialog and runs nothing until then.
#[derive(Debug)]
pub(super) struct DialogOpen;
impl fmt::Display for DialogOpen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a dialog is open on the page")
    }
}
impl std::error::Error for DialogOpen {}

#[derive(Clone)]
pub(super) struct Dialog {
    pub kind: String,
    pub message: String,
}

pub(super) struct Tab {
    pub number: u64,
    pub target: String,
    pub session: String,
    pub url: String,
    pub title: String,
    /// A navigation has started and its document has yet to replace this one.
    pub pending: bool,
    pub loader: String,
    /// Counts new documents and moves within one.
    pub moves: u64,
    pub dialog: Option<Dialog>,
    pub crashed: bool,
    /// Their IDs are unique in the browser. The request of a frame's document can
    /// start in one session and finish in another.
    requests: HashSet<String>,
    pub quiet: Instant,
}

impl Tab {
    pub(super) fn requests(&self) -> usize {
        self.requests.len()
    }
}

pub(super) struct Session {
    /// The tab's target.
    pub tab: String,
    /// The frame this session starts at. The same as the target for a page.
    pub frame: String,
    /// None for a page. A frame in another process hangs below this session.
    pub parent: Option<String>,
}

type Post = (Option<String>, &'static str, Value);

pub(super) struct State {
    pub tabs: Vec<Tab>,
    pub sessions: HashMap<String, Session>,
    pub logs: Logs,
    pub outbox: Vec<Post>,
    /// What a drag carries, once the page has started one.
    pub drag: Option<Value>,
    /// The file input that asked for files, as session and node.
    pub chooser: Option<(String, u64)>,
    opened: u64,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            tabs: Vec::new(),
            sessions: HashMap::new(),
            logs: Logs::new(),
            outbox: Vec::new(),
            drag: None,
            chooser: None,
            opened: 0,
        }
    }

    pub(super) fn tab(&self, target: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.target == target)
    }

    fn tab_of(&mut self, session: &str) -> Option<&mut Tab> {
        let target = &self.sessions.get(session)?.tab;
        self.tabs.iter_mut().find(|t| t.target == *target)
    }

    pub(super) fn dialog_in(&self, session: &str) -> bool {
        self.sessions
            .get(session)
            .and_then(|s| self.tab(&s.tab))
            .is_some_and(|t| t.dialog.is_some())
    }

    fn attached(&mut self, parent: Option<&str>, params: &Value) {
        let session = text(&params["sessionId"]);
        let target = &params["targetInfo"];
        let kind = target["type"].as_str().unwrap_or_default();
        let id = text(&target["targetId"]);
        let mut post = |method, params| self.outbox.push((Some(session.clone()), method, params));
        if matches!(
            kind,
            "page" | "iframe" | "worker" | "shared_worker" | "service_worker"
        ) {
            post("Runtime.enable", json!({}));
            post("Log.enable", json!({}));
            post(
                "Network.enable",
                json!({
                    "maxTotalBufferSize": 64 << 20,
                    "maxResourceBufferSize": 8 << 20,
                    "maxPostDataSize": 64 << 10,
                }),
            );
        }
        if matches!(kind, "page" | "iframe") {
            post("Page.enable", json!({}));
            post(
                "Target.setAutoAttach",
                json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
            );
        }
        if kind == "page" {
            // Pages behind another tab still take focus and keys.
            post(
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
            );
        }
        // The page starts only now, so nothing it logs is missed.
        post("Runtime.runIfWaitingForDebugger", json!({}));
        let tab = match (kind, parent.and_then(|p| self.sessions.get(p))) {
            ("page", _) => id.clone(),
            (_, Some(parent)) => parent.tab.clone(),
            _ => return,
        };
        if kind == "page" && self.tab(&id).is_none() {
            self.opened += 1;
            self.tabs.push(Tab {
                number: self.opened,
                target: id.clone(),
                session: session.clone(),
                url: text(&target["url"]),
                title: text(&target["title"]),
                pending: false,
                loader: String::new(),
                moves: 0,
                dialog: None,
                crashed: false,
                requests: HashSet::new(),
                quiet: Instant::now(),
            });
        }
        self.sessions.insert(
            session,
            Session {
                tab,
                // A worker has no frame. Its console and requests still count.
                frame: if matches!(kind, "page" | "iframe") {
                    id
                } else {
                    String::new()
                },
                parent: (kind != "page")
                    .then(|| parent.map(str::to_owned))
                    .flatten(),
            },
        );
    }

    fn detached(&mut self, session: &str) {
        let Some(gone) = self.sessions.remove(session) else {
            return;
        };
        if gone.parent.is_none() {
            self.tabs.retain(|t| t.target != gone.tab);
            self.sessions.retain(|_, s| s.tab != gone.tab);
        } else if let Some(tab) = self.tabs.iter_mut().find(|t| t.target == gone.tab) {
            // What it was loading went with it.
            let open = self.logs.unfinished(session);
            tab.requests.retain(|id| !open.contains(id));
        }
    }

    pub(super) fn event(&mut self, mut message: Value) {
        let method = text(&message["method"]);
        let session = text(&message["sessionId"]);
        let params = message["params"].take();
        match method.as_str() {
            "Target.attachedToTarget" => {
                return self.attached((!session.is_empty()).then_some(&session), &params);
            }
            "Target.detachedFromTarget" => return self.detached(&text(&params["sessionId"])),
            "Target.targetInfoChanged" => {
                let info = &params["targetInfo"];
                if let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .find(|t| info["targetId"] == t.target.as_str())
                {
                    tab.url = text(&info["url"]);
                    tab.title = text(&info["title"]);
                }
                return;
            }
            "Browser.downloadWillBegin" => {
                let frame = &params["frameId"];
                let file = super::snapshot::quote(&text(&params["suggestedFilename"]));
                if let Some(tab) = self
                    .sessions
                    .values()
                    .find(|s| *frame == s.frame.as_str())
                    .map(|s| s.tab.clone())
                    .or_else(|| Some(self.tabs.first()?.target.clone()))
                {
                    self.logs.note(&tab, &format!("download of {file} blocked"));
                }
                return;
            }
            "Input.dragIntercepted" => return self.drag = Some(params["data"].clone()),
            "Page.fileChooserOpened" => {
                return self.chooser = params["backendNodeId"].as_u64().map(|n| (session, n));
            }
            _ => (),
        }
        let Some(source) = self.sessions.get(&session) else {
            return;
        };
        let (target, main) = (source.tab.clone(), source.frame.clone());
        let is_page = source.parent.is_none();
        let logged = self.logs.event(&target, &session, &method, &params);
        let Some(tab) = self.tab_of(&session) else {
            return;
        };
        match method.as_str() {
            "Page.javascriptDialogOpening" => {
                tab.dialog = Some(Dialog {
                    kind: text(&params["type"]),
                    message: text(&params["message"]),
                })
            }
            "Page.javascriptDialogClosed" => tab.dialog = None,
            "Inspector.targetCrashed" => tab.crashed = true,
            "Network.requestWillBeSent" if logged => {
                // These stay open for as long as the page likes.
                if !matches!(params["type"].as_str(), Some("EventSource" | "Ping")) {
                    tab.requests.insert(text(&params["requestId"]));
                }
                tab.quiet = Instant::now();
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                if tab.requests.remove(&text(&params["requestId"])) {
                    tab.quiet = Instant::now();
                }
            }
            _ if !is_page => (),
            "Page.frameNavigated" if params["frame"].get("parentId").is_none() => {
                tab.pending = false;
                tab.crashed = false;
                tab.moves += 1;
                tab.loader = text(&params["frame"]["loaderId"]);
                tab.url = text(&params["frame"]["url"]);
                // The old document takes its unfinished requests with it.
                tab.requests.retain(|id| *id == tab.loader);
                tab.quiet = Instant::now();
                let url = tab.url.clone();
                self.logs.navigated(&target, &url);
            }
            "Page.navigatedWithinDocument" if params["frameId"] == main.as_str() => {
                tab.moves += 1;
                tab.url = text(&params["url"]);
            }
            "Page.frameRequestedNavigation"
                if params["frameId"] == main.as_str() && params["disposition"] == "currentTab" =>
            {
                tab.pending = true
            }
            "Page.frameStartedNavigating"
                if params["frameId"] == main.as_str()
                    && !text(&params["navigationType"]).ends_with("ameDocument") =>
            {
                tab.pending = true
            }
            "Page.frameStoppedLoading" if params["frameId"] == main.as_str() => tab.pending = false,
            _ => (),
        }
    }
}
