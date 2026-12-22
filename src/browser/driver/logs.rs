//! Console messages and network requests, kept from the first one a page makes
//! until newer ones need the room.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::VecDeque, time::Instant};

const MESSAGES: usize = 1000;
const REQUESTS: usize = 1000;
const EARLY: usize = 100;
const TEXT: usize = 4000;
const HEADERS: usize = 64 << 10;
const POST: usize = 64 << 10;

pub(super) struct Message {
    pub number: u64,
    tab: String,
    at: f32,
    /// `page` marks the start of a new document.
    level: String,
    text: String,
    place: String,
}

pub(super) struct Request {
    pub number: u64,
    tab: String,
    pub session: String,
    pub id: String,
    at: f32,
    method: String,
    pub url: String,
    kind: String,
    status: u64,
    mime: String,
    cached: bool,
    failure: Option<String>,
    started: f64,
    ended: Option<f64>,
    size: u64,
    sent: Map<String, Value>,
    received: Map<String, Value>,
    pub post: Option<String>,
    post_missing: bool,
    /// The headers came from the network and not from the page's view of them.
    exact: (bool, bool),
}

/// The headers of a request or its response as they were on the network. They come from
/// another process of the browser, now and then before the request they belong to.
struct Exact {
    tab: String,
    id: String,
    sent: bool,
    headers: Map<String, Value>,
}

pub(super) struct Logs {
    begun: Instant,
    messages: VecDeque<Message>,
    requests: VecDeque<Request>,
    /// Headers whose request has not come yet.
    early: VecDeque<Exact>,
    message: u64,
    request: u64,
}

/// Part of a log, for the command that asked.
#[derive(Serialize, Deserialize)]
pub(crate) struct Page {
    pub lines: Vec<Line>,
    /// Entries that match but are older than the ones shown.
    pub earlier: usize,
    /// The number to continue from.
    pub last: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Line {
    pub number: u64,
    /// A request can still get its outcome.
    pub done: bool,
    pub text: String,
}

fn cut(s: &str, limit: usize) -> String {
    match s.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.to_owned(),
    }
}

/// One line that a page cannot break out of.
pub(super) fn line(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\n' { '⏎' } else { c })
        .filter(|&c| super::shown(c))
        .collect()
}

/// A console argument as a developer would see it.
fn remote(value: &Value) -> String {
    if let Some(s) = value["value"].as_str() {
        return s.to_owned();
    }
    if let Some(properties) = value["preview"]["properties"].as_array() {
        let list = value["preview"]["subtype"] == "array";
        let mut parts: Vec<_> = properties
            .iter()
            .map(|p| {
                let v = p["value"].as_str().unwrap_or("…");
                let v = if p["type"] == "string" {
                    format!("{v:?}")
                } else {
                    v.to_owned()
                };
                if list {
                    v
                } else {
                    format!("{}: {v}", p["name"].as_str().unwrap_or_default())
                }
            })
            .collect();
        if value["preview"]["overflow"] == true {
            parts.push("…".into());
        }
        let parts = parts.join(", ");
        // An error keeps its stack, which says more than its fields.
        if value["subtype"] != "error" {
            return if list {
                format!("[{parts}]")
            } else {
                format!("{{{parts}}}")
            };
        }
    }
    if let Some(s) = value["description"].as_str() {
        return s.to_owned();
    }
    match &value["value"] {
        Value::Null => value["unserializableValue"]
            .as_str()
            .or(value["type"].as_str().filter(|t| *t == "undefined"))
            .unwrap_or("null")
            .to_owned(),
        v => v.to_string(),
    }
}

fn place(url: &Value, line: &Value, column: &Value) -> String {
    let Some(url) = url.as_str().filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let mut place = cut(url, 200);
    if let Some(n) = line.as_u64() {
        place += &format!(":{}", n + 1);
        if let Some(n) = column.as_u64() {
            place += &format!(":{}", n + 1);
        }
    }
    place
}

const HIDDEN: &[&str] = &[
    "auth",
    "cookie",
    "token",
    "secret",
    "password",
    "credential",
    "api-key",
    "apikey",
    "access-key",
    "session",
    "signature",
    "csrf",
    "xsrf",
    "jwt",
];

/// Keep what helps to debug, such as the scheme and the cookie names.
fn mask(name: &str, value: &str) -> String {
    let lower = name.to_ascii_lowercase();
    // These only name the server and what it wants.
    let known = lower == ":authority" || lower.ends_with("-authenticate");
    let hides = lower.ends_with("-key") || HIDDEN.iter().any(|word| lower.contains(word));
    if known || !hides {
        return value.to_owned();
    }
    let hidden = |s: &str| format!("[hidden, {} characters]", s.chars().count());
    if lower.contains("cookie") {
        let set = lower.starts_with("set-");
        return value
            .split(if set { '\n' } else { ';' })
            .map(|cookie| {
                // Only the first pair of Set-Cookie is a value. The rest says how it is kept.
                let (pair, rest) = match cookie.split_once(';') {
                    Some((pair, rest)) => (pair, format!(";{rest}")),
                    None => (cookie, String::new()),
                };
                match pair.trim().split_once('=') {
                    Some((name, value)) => format!("{name}={}{rest}", hidden(value)),
                    None => hidden(pair),
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    match value.split_once(' ') {
        Some((scheme, rest))
            if lower.ends_with("authorization")
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-') =>
        {
            format!("{scheme} {}", hidden(rest))
        }
        _ => hidden(value),
    }
}

fn headers(value: &Value) -> Map<String, Value> {
    let mut left = HEADERS;
    value
        .as_object()
        .into_iter()
        .flatten()
        .map_while(|(name, value)| {
            left = left.checked_sub(name.len() + value.as_str().map_or(0, str::len))?;
            Some((name.clone(), value.clone()))
        })
        .collect()
}

fn bytes(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{:.1} kB", n as f64 / 1e3),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl Request {
    pub(super) fn failed(&self) -> bool {
        self.failure.is_some() || self.status >= 400
    }

    /// Whether these are headers of this request that it does not have yet.
    fn lacks(&self, exact: &Exact) -> bool {
        let has = if exact.sent {
            self.exact.0
        } else {
            self.exact.1
        };
        !has && self.tab == exact.tab && self.id == exact.id
    }

    fn take(&mut self, exact: Exact) {
        if exact.sent {
            self.exact.0 = true;
            self.sent = exact.headers;
        } else {
            self.exact.1 = true;
            self.received = exact.headers;
        }
    }

    fn response(&mut self, response: &Value) {
        self.status = response["status"].as_u64().unwrap_or_default();
        self.mime = text(&response["mimeType"]);
        self.cached |= response["fromDiskCache"] == true;
        if !self.exact.1 {
            self.received = headers(&response["headers"]);
        }
    }

    fn outcome(&self) -> String {
        match &self.failure {
            Some(reason) => reason.clone(),
            None if self.status == 0 && self.ended.is_none() => "pending".into(),
            None if self.status == 0 => "done".into(),
            None => self.status.to_string(),
        }
    }

    fn line(&self) -> String {
        let mut line = format!(
            "#{} {} {} {}",
            self.number,
            self.outcome(),
            self.method,
            line(&cut(&self.url, 300)),
        );
        let mut notes = vec![self.kind.to_ascii_lowercase()];
        if self.cached {
            notes.push("cached".into());
        } else if self.size > 0 {
            notes.push(bytes(self.size));
        }
        if let Some(end) = self.ended {
            notes.push(format!("{:.0} ms", (end - self.started).max(0.0) * 1e3));
        }
        notes.push(format!("at {:.1} s", self.at));
        line += &format!("  ({})", notes.join(", "));
        line
    }

    pub(super) fn details(&self, credentials: bool) -> String {
        let list = |map: &Map<String, Value>| {
            map.iter()
                .map(|(name, value)| {
                    let value = value.as_str().unwrap_or_default();
                    let value = if credentials {
                        value.to_owned()
                    } else {
                        mask(name, value)
                    };
                    format!("  {}: {}\n", line(name), line(&value))
                })
                .collect::<String>()
        };
        let mut out = format!("{}\n", self.line());
        if self.url.chars().count() > 300 {
            out += &format!("Address  {}\n", line(&self.url));
        }
        if !self.mime.is_empty() {
            out += &format!("Type  {}\n", line(&self.mime));
        }
        out += &format!("Request headers\n{}", list(&self.sent));
        if let Some(post) = &self.post {
            out += &format!("Request body\n{post}\n");
        } else if self.post_missing {
            out += "Request body  not kept, too large or not text\n";
        }
        if self.status > 0 {
            out += &format!("Response headers\n{}", list(&self.received));
        }
        out
    }
}

impl Logs {
    pub(super) fn new() -> Self {
        Self {
            begun: Instant::now(),
            messages: VecDeque::new(),
            requests: VecDeque::new(),
            early: VecDeque::new(),
            message: 0,
            request: 0,
        }
    }

    fn at(&self) -> f32 {
        self.begun.elapsed().as_secs_f32()
    }

    fn say(&mut self, tab: &str, level: &str, text: &str, place: String) {
        if self.messages.len() >= MESSAGES {
            self.messages.pop_front();
        }
        self.message += 1;
        self.messages.push_back(Message {
            number: self.message,
            tab: tab.to_owned(),
            at: self.at(),
            level: level.to_owned(),
            text: cut(text, TEXT),
            place,
        });
    }

    pub(super) fn navigated(&mut self, tab: &str, url: &str) {
        self.say(tab, "page", url, String::new());
    }

    pub(super) fn note(&mut self, tab: &str, text: &str) {
        self.say(tab, "browser", text, String::new());
    }

    /// A frame's document can finish in another session than it started in.
    fn latest(&mut self, tab: &str, id: &Value) -> Option<&mut Request> {
        self.requests
            .iter_mut()
            .rev()
            .find(|r| r.tab == tab && *id == r.id.as_str())
    }

    pub(super) fn unfinished(&self, session: &str) -> Vec<String> {
        self.requests
            .iter()
            .filter(|r| r.session == session && r.ended.is_none())
            .map(|r| r.id.clone())
            .collect()
    }

    /// Whether the event was worth keeping.
    pub(super) fn event(&mut self, tab: &str, session: &str, method: &str, p: &Value) -> bool {
        match method {
            "Runtime.consoleAPICalled" => {
                let args = p["args"].as_array().map(Vec::as_slice).unwrap_or_default();
                let words: Vec<_> = args.iter().map(remote).collect();
                let level = match p["type"].as_str().unwrap_or("log") {
                    "assert" => "error",
                    level => level,
                };
                let frame = &p["stackTrace"]["callFrames"][0];
                let place = place(&frame["url"], &frame["lineNumber"], &frame["columnNumber"]);
                self.say(tab, level, &words.join(" "), place);
            }
            "Runtime.exceptionThrown" => {
                let e = &p["exceptionDetails"];
                let what = &e["exception"];
                let mut said = text(&e["text"]);
                if what.is_object() {
                    said += &format!(" {}", remote(what));
                }
                let place = place(&e["url"], &e["lineNumber"], &e["columnNumber"]);
                self.say(tab, "error", &said, place);
            }
            "Log.entryAdded" => {
                let e = &p["entry"];
                let place = place(&e["url"], &e["lineNumber"], &Value::Null);
                self.say(
                    tab,
                    e["level"].as_str().unwrap_or("info"),
                    e["text"].as_str().unwrap_or_default(),
                    place,
                );
            }
            "Network.requestWillBeSent" => {
                let request = &p["request"];
                let url = request["url"].as_str().unwrap_or_default();
                if url.starts_with("data:") {
                    return false;
                }
                let time = p["timestamp"].as_f64().unwrap_or_default();
                // A redirect repeats the request's ID with the next address.
                if p.get("redirectResponse").is_some()
                    && let Some(old) = self.latest(tab, &p["requestId"])
                {
                    old.response(&p["redirectResponse"]);
                    old.ended = Some(time);
                }
                if self.requests.len() >= REQUESTS {
                    self.requests.pop_front();
                }
                self.request += 1;
                let number = self.request;
                let post = request["postData"].as_str().filter(|s| s.len() <= POST);
                self.requests.push_back(Request {
                    number: self.request,
                    tab: tab.to_owned(),
                    session: session.to_owned(),
                    id: text(&p["requestId"]),
                    at: self.at(),
                    method: text(&request["method"]),
                    url: cut(url, 8192),
                    kind: p["type"].as_str().unwrap_or("other").to_owned(),
                    status: 0,
                    mime: String::new(),
                    cached: false,
                    failure: None,
                    started: time,
                    ended: None,
                    size: 0,
                    sent: headers(&request["headers"]),
                    received: Map::new(),
                    post: post.map(str::to_owned),
                    post_missing: post.is_none() && request["hasPostData"] == true,
                    exact: (false, false),
                });
                self.settle(number);
            }
            "Network.requestWillBeSentExtraInfo" | "Network.responseReceivedExtraInfo" => {
                let early = Exact {
                    tab: tab.to_owned(),
                    id: text(&p["requestId"]),
                    sent: method.starts_with("Network.requestWill"),
                    headers: headers(&p["headers"]),
                };
                // Redirects share an ID. Their headers arrive in the same order.
                match self.requests.iter_mut().find(|r| r.lacks(&early)) {
                    Some(r) => r.take(early),
                    None => {
                        if self.early.len() >= EARLY {
                            self.early.pop_front();
                        }
                        self.early.push_back(early);
                    }
                }
            }
            "Network.requestServedFromCache" => {
                if let Some(r) = self.latest(tab, &p["requestId"]) {
                    r.cached = true;
                }
            }
            "Network.responseReceived" => {
                if let Some(r) = self.latest(tab, &p["requestId"]) {
                    r.response(&p["response"]);
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                if let Some(r) = self.latest(tab, &p["requestId"]) {
                    r.ended = p["timestamp"].as_f64();
                    r.session = session.to_owned();
                    if method == "Network.loadingFinished" {
                        r.size = p["encodedDataLength"].as_f64().unwrap_or_default() as u64;
                    } else {
                        let reason = if p["canceled"] == true {
                            "canceled"
                        } else {
                            p["blockedReason"]
                                .as_str()
                                .or(p["errorText"].as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("failed")
                        };
                        r.failure = Some(line(reason));
                    }
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn console(&self, tab: &str, errors: bool, after: u64, limit: usize) -> Page {
        let of: Vec<_> = self
            .messages
            .iter()
            .filter(|m| m.tab == tab && m.number > after && (!errors || m.level == "error"))
            .collect();
        let earlier = of.len().saturating_sub(limit);
        Page {
            lines: of[earlier..]
                .iter()
                .map(|m| {
                    let place = if m.place.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", line(&m.place))
                    };
                    let level = if m.level == "page" {
                        "opened"
                    } else {
                        &m.level
                    };
                    Line {
                        number: m.number,
                        done: true,
                        text: format!(
                            "#{} {:.1}s {level}  {}{place}",
                            m.number,
                            m.at,
                            line(&m.text)
                        ),
                    }
                })
                .collect(),
            earlier,
            last: self.message,
        }
    }

    pub(super) fn network(&self, tab: &str, failed: bool, after: u64, limit: usize) -> Page {
        let of: Vec<_> = self
            .requests
            .iter()
            .filter(|r| r.tab == tab && r.number > after && (!failed || r.failed()))
            .collect();
        let earlier = of.len().saturating_sub(limit);
        Page {
            lines: of[earlier..]
                .iter()
                .map(|r| Line {
                    number: r.number,
                    done: r.ended.is_some(),
                    text: r.line(),
                })
                .collect(),
            earlier,
            last: self.request,
        }
    }

    /// Gives a new request the headers that came before it.
    fn settle(&mut self, number: u64) {
        let Some(r) = self.requests.iter_mut().find(|r| r.number == number) else {
            return;
        };
        while let Some(at) = self.early.iter().position(|e| r.lacks(e)) {
            r.take(self.early.remove(at).unwrap());
        }
    }

    pub(super) fn request(&self, number: u64) -> Option<&Request> {
        self.requests.iter().find(|r| r.number == number)
    }

    pub(super) fn errors(&self, tab: &str, after: u64) -> usize {
        self.messages
            .iter()
            .filter(|m| m.tab == tab && m.number > after && m.level == "error")
            .count()
    }

    pub(super) fn last(&self) -> u64 {
        self.message
    }

    pub(super) fn waiting(&self, tab: &str) -> Vec<String> {
        self.requests
            .iter()
            .filter(|r| r.tab == tab && r.ended.is_none() && r.failure.is_none())
            .map(Request::line)
            .take(5)
            .collect()
    }

    pub(super) fn clear_console(&mut self, tab: &str) {
        self.messages.retain(|m| m.tab != tab);
    }

    pub(super) fn clear_network(&mut self, tab: &str) {
        self.requests.retain(|r| r.tab != tab);
        self.early.retain(|e| e.tab != tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn credentials_leave_only_what_helps() {
        assert_eq!(mask("accept", "text/html"), "text/html");
        assert_eq!(
            mask("Authorization", "Bearer abc.def"),
            "Bearer [hidden, 7 characters]"
        );
        assert_eq!(mask("authorization", "abcdef"), "[hidden, 6 characters]");
        assert_eq!(
            mask("Cookie", "sid=abc; theme=dark"),
            "sid=[hidden, 3 characters]; theme=[hidden, 4 characters]"
        );
        assert_eq!(
            mask("set-cookie", "sid=abc; Path=/; HttpOnly"),
            "sid=[hidden, 3 characters]; Path=/; HttpOnly"
        );
        assert_eq!(mask("WWW-Authenticate", "Bearer realm=a"), "Bearer realm=a");
        for name in [
            "X-Api-Key",
            "x-csrf-token",
            "X-Amz-Security-Token",
            "Ocp-Apim-Subscription-Key",
        ] {
            assert!(!mask(name, "s3cret").contains("s3cret"), "{name}");
        }
    }

    fn sent(id: &str, url: &str) -> Value {
        json!({"requestId": id, "type": "Fetch", "timestamp": 1.0,
            "request": {"url": url, "method": "GET", "headers": {"Cookie": "a=secret"}}})
    }

    #[test]
    fn a_redirect_is_two_requests_with_their_own_headers() {
        let mut logs = Logs::new();
        logs.event(
            "t",
            "s",
            "Network.requestWillBeSent",
            &sent("1", "http://a/"),
        );
        let extra = |v| json!({"requestId": "1", "headers": {"x": v}});
        logs.event("t", "s", "Network.responseReceivedExtraInfo", &extra("one"));
        let mut next = sent("1", "http://b/");
        next["redirectResponse"] = json!({"status": 302, "headers": {}});
        logs.event("t", "s", "Network.requestWillBeSent", &next);
        logs.event("t", "s", "Network.responseReceivedExtraInfo", &extra("two"));
        logs.event(
            "t",
            "s",
            "Network.responseReceived",
            &json!({"requestId": "1", "response": {"status": 404, "headers": {}}}),
        );
        let all = logs.network("t", false, 0, 10).lines;
        assert!(all[0].text.starts_with("#1 302 GET http://a/"));
        assert!(all[1].text.starts_with("#2 404 GET http://b/"));
        assert_eq!(logs.network("t", true, 0, 10).lines.len(), 1);
        assert!(logs.request(1).unwrap().details(false).contains("x: one"));
        let second = logs.request(2).unwrap();
        assert!(second.details(false).contains("x: two"));
        assert!(!second.details(false).contains("secret"));
        assert!(second.details(true).contains("a=secret"));
        assert!(logs.network("other", false, 0, 10).lines.is_empty());
    }

    #[test]
    fn headers_that_come_before_their_request_are_kept_for_it() {
        let mut logs = Logs::new();
        let mut event = |name: &str, params: Value| logs.event("t", "s", name, &params);
        let extra = |v| json!({"requestId": "1", "headers": {"x": v}});
        event("Network.requestWillBeSentExtraInfo", extra("sent one"));
        event("Network.responseReceivedExtraInfo", extra("one"));
        event("Network.responseReceivedExtraInfo", extra("two"));
        let request =
            |url: &str| json!({"requestId": "1", "request": {"method": "GET", "url": url}});
        event("Network.requestWillBeSent", request("http://a/"));
        let mut next = request("http://b/");
        next["redirectResponse"] = json!({"status": 302, "headers": {}});
        event("Network.requestWillBeSent", next);
        let end = json!({"requestId": "1", "response": {"status": 200, "headers": {}}});
        event("Network.responseReceived", end);
        let first = logs.request(1).unwrap().details(false);
        assert!(first.contains("x: sent one") && first.contains("x: one"));
        assert!(logs.request(2).unwrap().details(false).contains("x: two"));
        assert!(logs.early.is_empty());
    }

    #[test]
    fn old_entries_make_room_and_the_count_says_so() {
        let mut logs = Logs::new();
        for i in 0..MESSAGES + 5 {
            logs.note("t", &format!("{i}\u{1b}[31m\nnext"));
        }
        assert_eq!(logs.messages.len(), MESSAGES);
        let page = logs.console("t", false, 0, 3);
        assert_eq!((page.lines.len(), page.earlier), (3, MESSAGES - 3));
        assert_eq!(page.last, MESSAGES as u64 + 5);
        assert!(
            page.lines
                .iter()
                .all(|l| !l.text.contains(['\n', '\u{1b}']))
        );
        assert!(logs.console("t", true, 0, 3).lines.is_empty());
        assert!(logs.console("t", false, page.last, 3).lines.is_empty());
    }
}
