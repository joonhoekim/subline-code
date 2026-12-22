//! The page as short text, from the accessibility tree. A reference names one
//! element of one document for good. Numbers are never given out twice, so an
//! old one can only miss.
use super::Frame;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

const NAME: usize = 120;
const REFS: usize = 20_000;
const DEEP: usize = 200;

#[derive(Clone, Debug)]
pub(super) struct Ref {
    pub tab: String,
    pub frame: String,
    pub loader: String,
    pub node: u64,
    pub role: String,
    pub name: String,
}

pub(super) enum Lookup {
    Found(Ref),
    Stale,
    Unknown,
}

#[derive(Default)]
pub(super) struct Refs {
    last: u64,
    all: BTreeMap<u64, Ref>,
    numbers: HashMap<(String, String, u64), u64>,
}

impl Refs {
    fn number(&mut self, new: Ref) -> u64 {
        let key = (new.frame.clone(), new.loader.clone(), new.node);
        let number = *self.numbers.entry(key).or_insert_with(|| {
            self.last += 1;
            self.last
        });
        self.all.insert(number, new);
        number
    }

    /// Forget documents that are gone. `live` holds the frames of this tab.
    pub(super) fn keep(&mut self, tab: &str, live: &[Frame]) {
        let current: HashSet<_> = live.iter().map(|f| (&f.id, &f.loader)).collect();
        self.all
            .retain(|_, r| r.tab != tab || current.contains(&(&r.frame, &r.loader)));
        while self.all.len() > REFS {
            self.all.pop_first();
        }
        let all = &self.all;
        self.numbers.retain(|_, n| all.contains_key(n));
    }

    pub(super) fn get(&self, number: u64) -> Lookup {
        match self.all.get(&number) {
            Some(r) => Lookup::Found(r.clone()),
            None if number > 0 && number <= self.last => Lookup::Stale,
            None => Lookup::Unknown,
        }
    }
}

/// The accessibility tree of one frame.
pub(super) struct Tree {
    nodes: Vec<Value>,
    index: HashMap<String, usize>,
    /// Elements that react to a click without saying so to a screen reader.
    pub clickable: HashSet<u64>,
}

fn role(node: &Value) -> &str {
    node["role"]["value"].as_str().unwrap_or_default()
}

fn plain(node: &Value) -> String {
    let name = &node["name"]["value"];
    name.as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Tree {
    pub(super) fn new(mut tree: Value) -> Self {
        let nodes: Vec<Value> = match tree["nodes"].take() {
            Value::Array(nodes) => nodes,
            _ => Vec::new(),
        };
        let index = nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| Some((n["nodeId"].as_str()?.to_owned(), i)))
            .collect();
        Self {
            nodes,
            index,
            clickable: HashSet::new(),
        }
    }

    fn children(&self, i: usize) -> impl Iterator<Item = usize> {
        self.nodes[i]["childIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| self.index.get(id.as_str()?).copied())
    }

    pub(super) fn find(&self, node: u64) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n["backendDOMNodeId"] == node)
    }

    /// The text drawn below a node, for one that has no name.
    fn words(&self, i: usize) -> String {
        let mut out = String::new();
        let mut stack = vec![i];
        while let Some(i) = stack.pop() {
            if out.len() > NAME * 4 {
                break;
            }
            let node = &self.nodes[i];
            if role(node) == "StaticText" || (role(node) == "image" && node["ignored"] != true) {
                let name = plain(node);
                if !name.is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out += &name;
                }
                continue;
            }
            let children: Vec<_> = self.children(i).collect();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    /// The role and name an element goes by in a snapshot.
    pub(super) fn identity(&self, i: usize) -> (String, String) {
        let node = &self.nodes[i];
        let mut kind = role(node);
        let mut name = plain(node);
        if node["ignored"] == true || matches!(kind, "" | "generic" | "none" | "presentation") {
            kind = if editable(node) {
                "editable"
            } else {
                "clickable"
            };
        }
        // What a person writes into it is not its name.
        if name.is_empty() && !takes_text(kind) && kind != "editable" {
            name = self.words(i);
        }
        (tidy(kind).to_owned(), cut(&name, NAME))
    }
}

/// Where editing starts, not every element inside.
fn editable(node: &Value) -> bool {
    let has = |name: &str, value: Value| {
        node["properties"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["name"] == name && p["value"]["value"] == value)
    };
    has("editable", "richtext".into()) && has("focusable", true.into())
}

fn takes_text(role: &str) -> bool {
    matches!(role, "textbox" | "searchbox" | "combobox" | "spinbutton")
}

fn cut(s: &str, limit: usize) -> String {
    let mut out: String = s
        .chars()
        .filter(|&c| super::shown(c))
        .take(limit + 1)
        .collect();
    if out.chars().count() > limit {
        out.pop();
        out.push('…');
    }
    out
}

/// A name in quotes that its text cannot close.
pub(crate) fn quote(s: &str) -> String {
    let s: String = s.chars().filter(|&c| super::shown(c)).collect();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Chrome's internal spellings of common roles.
fn tidy(role: &str) -> &str {
    match role {
        "RootWebArea" => "document",
        "Iframe" | "IframePresentational" => "iframe",
        "image" => "img",
        "LayoutTable" => "table",
        "LayoutTableRow" => "row",
        "LayoutTableCell" => "cell",
        "DescriptionList" => "list",
        "DisclosureTriangle" | "DisclosureTriangleGrouped" => "summary",
        "Date" | "DateTime" | "InputTime" => "date",
        "ColorWell" => "color",
        "ToggleButton" => "button",
        "PopUpButton" | "ComboBoxSelect" => "combobox",
        "ListBoxOption" | "MenuListOption" => "option",
        "Video" => "video",
        "Audio" => "audio",
        "Canvas" => "canvas",
        role => role,
    }
}

const USABLE: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "combobox",
    "listbox",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "option",
    "treeitem",
    "summary",
    "date",
    "color",
    "video",
    "audio",
    "clickable",
];

/// Worth a line of their own even without a name.
const STRUCTURE: &[&str] = &[
    "heading",
    "list",
    "listitem",
    "table",
    "grid",
    "row",
    "cell",
    "gridcell",
    "columnheader",
    "rowheader",
    "dialog",
    "alertdialog",
    "alert",
    "status",
    "banner",
    "navigation",
    "main",
    "complementary",
    "contentinfo",
    "search",
    "form",
    "menu",
    "menubar",
    "tablist",
    "tabpanel",
    "toolbar",
    "tree",
    "iframe",
    "canvas",
    "progressbar",
    "meter",
    "separator",
    "log",
    "tooltip",
];

/// Only with a name do these say something.
const NAMED: &[&str] = &["img", "region", "group", "radiogroup", "figure", "article"];

fn states(node: &Value, addresses: bool) -> String {
    let mut out = String::new();
    let mut address = None;
    for p in node["properties"].as_array().into_iter().flatten() {
        let value = &p["value"]["value"];
        let on = *value == true || *value == "true";
        let word = match p["name"].as_str().unwrap_or_default() {
            "disabled" if on => "disabled",
            "focused" if on => "focused",
            "required" if on => "required",
            "readonly" if on => "read-only",
            "selected" if on => "selected",
            "modal" if on => "modal",
            "multiselectable" if on => "multiple",
            "busy" if on => "busy",
            "expanded" if on => "expanded",
            "expanded" => "collapsed",
            "checked" if on => "checked",
            "checked" if *value == "mixed" => "partly checked",
            "checked" => "not checked",
            "pressed" if on => "pressed",
            "pressed" => "not pressed",
            "invalid" if !matches!(value.as_str(), None | Some("false" | "")) => "invalid",
            "level" => {
                if matches!(role(node), "heading" | "treeitem")
                    && let Some(n) = value.as_u64()
                {
                    out += &format!(" level {n}");
                }
                continue;
            }
            "url" if addresses => {
                address = value.as_str();
                continue;
            }
            _ => continue,
        };
        out += " ";
        out += word;
    }
    let value = &node["value"]["value"];
    let value = value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_f64().map(|n| n.to_string()));
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        out += &format!(" = {}", quote(&cut(&value, NAME)));
    }
    if let Some(url) = address {
        out += &format!(" -> {}", cut(url, 300));
    }
    out
}

pub(in crate::browser) struct Entry {
    pub number: u64,
    pub role: String,
    pub name: String,
}

pub(super) struct Options {
    pub interactive: bool,
    pub depth: Option<usize>,
    pub addresses: bool,
}

pub(super) struct Snapshot<'a> {
    frames: &'a [Frame],
    trees: &'a [Option<Tree>],
    refs: &'a mut Refs,
    options: Options,
    tab: &'a str,
    pub lines: Vec<String>,
    pub entries: Vec<Entry>,
    /// Lines left out below the requested depth.
    pub deeper: usize,
    /// The name of the control drawn last.
    named: Option<String>,
}

impl<'a> Snapshot<'a> {
    pub(super) fn new(
        frames: &'a [Frame],
        trees: &'a [Option<Tree>],
        refs: &'a mut Refs,
        options: Options,
        tab: &'a str,
    ) -> Self {
        Self {
            frames,
            trees,
            refs,
            options,
            tab,
            lines: Vec::new(),
            entries: Vec::new(),
            deeper: 0,
            named: None,
        }
    }

    fn put(&mut self, depth: usize, line: String) -> bool {
        if self.options.depth.is_some_and(|max| depth >= max) {
            self.deeper += 1;
            return false;
        }
        self.lines.push(format!("{}{line}", "  ".repeat(depth)));
        true
    }

    fn say(&mut self, depth: usize, text: &mut Vec<String>) {
        let words = text.join(" ");
        text.clear();
        // A label right after its control repeats the name on the line above.
        let label = self.named.take();
        if !words.is_empty() && !self.options.interactive && label != Some(words.clone()) {
            self.put(depth, format!("text {}", quote(&cut(&words, 1000))));
        }
    }

    pub(super) fn frame(&mut self, frame: usize, depth: usize) {
        match &self.trees[frame] {
            Some(tree) if !tree.nodes.is_empty() => self.node(frame, 0, depth),
            _ => {
                self.put(depth, "(this frame could not be read)".into());
            }
        }
    }

    pub(super) fn node(&mut self, frame: usize, i: usize, depth: usize) {
        let mut text = Vec::new();
        self.walk(frame, i, depth, "", &mut text, 0);
        self.say(depth, &mut text);
    }

    /// Consecutive text collects in `text` until something else is drawn.
    fn walk(
        &mut self,
        frame: usize,
        i: usize,
        depth: usize,
        named: &str,
        text: &mut Vec<String>,
        level: usize,
    ) {
        let trees = self.trees;
        let Some(tree) = trees[frame].as_ref().filter(|_| level < DEEP) else {
            return;
        };
        let node = &tree.nodes[i];
        let ignored = node["ignored"] == true;
        let kind = tidy(role(node));
        if kind == "StaticText" && !ignored {
            let words = plain(node);
            // The parent's line already says it.
            if !words.is_empty() && !named.contains(words.as_str()) {
                text.push(words);
            }
            return;
        }
        if matches!(kind, "InlineTextBox" | "ListMarker" | "LineBreak") {
            return;
        }
        let id = node["backendDOMNodeId"].as_u64();
        let editable = editable(node);
        let root = kind == "document";
        let usable = !ignored && USABLE.contains(&kind);
        let extra = !usable
            && !root
            && (id.is_some_and(|id| tree.clickable.contains(&id)) || editable && !ignored);
        let mut inner = depth;
        let mut below = named.to_owned();
        if usable || extra {
            let (role, name) = tree.identity(i);
            // The label in front of it says the same.
            if text.last().is_some_and(|t| *t == name) {
                text.pop();
            }
            self.say(depth, text);
            // An element that only reacts to clicks and shows nothing is of no use.
            if extra && name.is_empty() && role == "clickable" {
                return self.inside(frame, i, depth, named, text, level);
            }
            let number = self.refs.number(Ref {
                tab: self.tab.to_owned(),
                frame: self.frames[frame].id.clone(),
                loader: self.frames[frame].loader.clone(),
                node: id.unwrap_or_default(),
                role: role.clone(),
                name: name.clone(),
            });
            let mut line = format!("@e{number} {role}");
            if !name.is_empty() {
                line += &format!(" {}", quote(&name));
            }
            line += &states(node, self.options.addresses);
            self.put(depth, line);
            self.named =
                matches!(role.as_str(), "checkbox" | "radio" | "switch").then(|| name.clone());
            self.entries.push(Entry {
                number,
                role: role.clone(),
                name: name.clone(),
            });
            // The value already shows what a text field holds.
            if takes_text(&role) && !editable && role != "combobox"
                || matches!(role.as_str(), "date" | "color")
            {
                return;
            }
            inner += 1;
            below = plain(node);
            if editable {
                // The value on this line shows a short text whole.
                let value = node["value"]["value"].as_str().unwrap_or_default();
                if value.chars().count() <= NAME {
                    below = value.to_owned();
                }
            } else if below.is_empty() && !takes_text(&role) {
                below = tree.words(i);
            }
        } else if !ignored
            && !root
            && (STRUCTURE.contains(&kind) || NAMED.contains(&kind) && !plain(node).is_empty())
        {
            let name = plain(node);
            if !self.options.interactive || matches!(kind, "iframe" | "dialog" | "alertdialog") {
                self.say(depth, text);
                let mut line = kind.to_owned();
                if !name.is_empty() {
                    line += &format!(" {}", quote(&cut(&name, NAME)));
                }
                line += &states(node, false);
                self.put(depth, line);
                inner += 1;
                below = name;
            }
        } else if !ignored && matches!(kind, "paragraph" | "Section" | "blockquote") {
            // Paragraphs stay apart, without a line of their own.
            self.say(depth, text);
            self.inside(frame, i, depth, named, text, level);
            return self.say(depth, text);
        }
        if inner == depth {
            self.inside(frame, i, depth, named, text, level);
        } else {
            let mut own = Vec::new();
            self.inside(frame, i, inner, &below, &mut own, level);
            self.say(inner, &mut own);
        }
        // The document inside a frame element.
        if let Some(child) = id.and_then(|id| {
            self.frames
                .iter()
                .position(|f| f.parent == Some(frame) && f.owner == Some(id))
        }) {
            self.frame(child, inner);
        }
    }

    fn inside(
        &mut self,
        frame: usize,
        i: usize,
        depth: usize,
        named: &str,
        text: &mut Vec<String>,
        level: usize,
    ) {
        let trees = self.trees;
        let Some(tree) = trees[frame].as_ref() else {
            return;
        };
        for child in tree.children(i) {
            self.walk(frame, child, depth, named, text, level + 1);
        }
    }
}

/// Nodes with a click listener or a hand pointer, per frame.
pub(super) fn clickable(snapshot: &Value) -> HashMap<String, HashSet<u64>> {
    let strings = &snapshot["strings"];
    let string = |i: &Value| strings[i.as_u64().unwrap_or(u64::MAX) as usize].as_str();
    let mut out = HashMap::new();
    for document in snapshot["documents"].as_array().into_iter().flatten() {
        let nodes = &document["nodes"];
        let ids = nodes["backendNodeId"].as_array().map(Vec::as_slice);
        let ids: &[Value] = ids.unwrap_or_default();
        let parents = nodes["parentIndex"].as_array().map(Vec::as_slice);
        let parents = parents.unwrap_or_default();
        let types = &nodes["nodeType"];
        let mut hand = HashSet::new();
        let layout = &document["layout"];
        for (row, at) in layout["nodeIndex"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if string(&layout["styles"][row][0]) == Some("pointer")
                && let Some(at) = at.as_u64()
                && types[at as usize] == 1
            {
                hand.insert(at as usize);
            }
        }
        let above = |i: usize| parents.get(i).and_then(Value::as_i64).unwrap_or(-1);
        let mut found: HashSet<usize> = HashSet::new();
        // The pointer is inherited. Only the element that sets it counts.
        found.extend(
            hand.iter()
                .filter(|&&i| usize::try_from(above(i)).is_ok_and(|p| !hand.contains(&p))),
        );
        let listening: HashSet<usize> = nodes["isClickable"]["index"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| Some(i.as_u64()? as usize))
            .collect();
        // Frameworks listen on the root for everyone below. Skip an element
        // with something else to click inside.
        let mut outer = HashSet::new();
        for &i in listening.iter().chain(&hand) {
            let mut at = above(i);
            while let Ok(p) = usize::try_from(at) {
                if !outer.insert(p) {
                    break;
                }
                at = above(p);
            }
        }
        found.extend(listening.iter().filter(|i| !outer.contains(i)));
        if let Some(frame) = string(&document["frameId"]) {
            out.insert(
                frame.to_owned(),
                found
                    .into_iter()
                    .filter_map(|i| ids.get(i)?.as_u64())
                    .collect(),
            );
        }
    }
    out
}

/// Whether two names are close enough to suggest one for the other.
pub(super) fn alike(wanted: &str, name: &str) -> bool {
    let words = |s: &str| {
        let mut spaced = String::new();
        let mut before = ' ';
        // Split camelCase too.
        for c in s.chars() {
            if c.is_uppercase() && before.is_lowercase() {
                spaced.push(' ');
            }
            spaced.push(if c.is_alphanumeric() { c } else { ' ' });
            before = c;
        }
        let words: Vec<_> = spaced
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        words
    };
    let common = [
        "button", "input", "div", "span", "type", "name", "data", "the",
    ];
    let names = words(name);
    words(wanted)
        .iter()
        .filter(|w| w.chars().count() >= 2 && !common.contains(&w.as_str()))
        .any(|w| {
            names.iter().any(|n| {
                n == w
                    || (w.chars().count() >= 3 && n.contains(w.as_str()))
                    || (n.chars().count() >= 3 && w.contains(n.as_str()))
                    || distance(w, n) <= w.chars().count() / 4
            })
        })
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().take(64).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().take(64).enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (corner + usize::from(x != *y)).min(row[j].min(row[j + 1]) + 1);
            corner = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_never_given_to_another_element() {
        let frame = |loader: &str| Frame {
            id: "f".into(),
            loader: loader.into(),
            ..Frame::default()
        };
        let element = |loader: &str, node| Ref {
            tab: "t".into(),
            frame: "f".into(),
            loader: loader.into(),
            node,
            role: "button".into(),
            name: "Save".into(),
        };
        let mut refs = Refs::default();
        assert_eq!(refs.number(element("one", 7)), 1);
        assert_eq!(refs.number(element("one", 8)), 2);
        assert_eq!(refs.number(element("one", 7)), 1);
        refs.keep("t", &[frame("two")]);
        assert!(matches!(refs.get(1), Lookup::Stale));
        assert!(matches!(refs.get(3), Lookup::Unknown));
        assert!(matches!(refs.get(0), Lookup::Unknown));
        assert_eq!(refs.number(element("two", 7)), 3);
        assert!(matches!(refs.get(3), Lookup::Found(_)));
    }

    #[test]
    fn names_that_are_close_are_suggested() {
        assert!(alike("#save-btn", "Save changes"));
        assert!(alike("button.submitForm", "Submit"));
        assert!(alike("#pasword", "Password"));
        assert!(!alike("#save", "Cancel"));
        assert!(!alike("button", "Button bar"));
    }

    #[test]
    fn a_name_cannot_close_its_quotes() {
        assert_eq!(quote("a\" @e9 button \"b\\"), r#""a\" @e9 button \"b\\""#);
        assert_eq!(quote("a\n\u{1b}[2Jb\u{202e}"), "\"a[2Jb\"");
    }
}
