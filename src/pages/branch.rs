//! A branch: where it stands, what can be done, a merge or rebase that waits,
//! its conflicts, and the commits a push or pull would move. All of it is one
//! list, so that a small window shows everything too.
use super::Saved;
use crate::{
    Action, App, Worktree,
    app::{
        BranchAction, Command, HandAction,
        branch::{Desk, Report, desk_at},
        command::{branch as key, instructions as hand},
        commit::root,
        staging::files,
    },
    branch::{
        Destination, Range, Snapshot, commits,
        conflict::Side,
        operation::{Kind, Operation},
        task::{Step, place},
    },
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, label, paint, row, strip, wrap},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Stylize},
    text::Line,
};
use std::{
    path::{Component, Path},
    time::SystemTime,
};
use unicode_width::UnicodeWidthStr;

pub fn title(dir: &Path) -> String {
    if dir.as_os_str().is_empty() {
        "⎇ Branch".into()
    } else {
        format!("⎇ {}", label(dir))
    }
}

pub fn heading(w: &Worktree, dir: &Path) -> String {
    format!("Branch  /  {}", label(&root(w, dir)))
}

pub fn save(dir: &Path) -> Option<Saved> {
    dir.to_str().map(|dir| Saved::Branch(dir.into()))
}

pub fn restore(w: &Worktree, dir: &Path) -> Option<super::Page> {
    let mut parts = dir.components();
    let fits = match (parts.next(), parts.next()) {
        (None, _) => w.tree.git,
        (Some(Component::Normal(_)), None) => !w.tree.git,
        _ => false,
    };
    fits.then(|| super::Page::Branch(dir.to_owned()))
}

pub fn scroll(app: &App, tab: usize, delta: i32) {
    if let Some(desk) = desk_at(app, tab) {
        desk.scroll(delta);
    }
}

pub fn step(app: &App, delta: i32) -> Option<Action> {
    let tab = app.current().active?;
    let desk = desk_at(app, tab)?;
    desk.file()?;
    Some(Action::Branch(BranchAction::Move(tab, delta)))
}

pub fn enter(app: &App) -> Option<Action> {
    let tab = app.current().active?;
    desk_at(app, tab)?.file()?;
    Some(Action::Branch(BranchAction::File(tab)))
}

struct Button {
    key: String,
    title: String,
    main: bool,
    action: Action,
}

enum Item {
    Text(String, Color),
    Head(String),
    Buttons(Vec<Button>),
    /// A commit: hash, subject and author.
    Commit(String, String, String),
    File(usize, String, String),
}

struct Page<'a> {
    app: &'a App,
    tab: usize,
    width: u16,
    items: Vec<Item>,
}

impl Page<'_> {
    fn say(&mut self, text: &str, ink: Color) {
        let lines = wrap(&clean(text), usize::from(self.width).max(1));
        let lines = lines.into_iter().map(|l| Item::Text(l, ink));
        self.items.extend(lines);
    }

    fn gap(&mut self) {
        self.items.push(Item::Text(String::new(), Color::Reset));
    }

    fn act(&self, action: fn(usize) -> BranchAction) -> Action {
        Action::Branch(action(self.tab))
    }

    /// As many buttons on a line as fit.
    fn buttons(&mut self, all: Vec<(&Command, String, bool, Action)>) {
        let keys = self.app.show_keys() && self.width >= 40;
        let (mut line, mut used) = (vec![], 0);
        for (command, title, main, action) in all {
            let button = Button {
                key: if keys { command.key() } else { String::new() },
                title: clean(&title),
                main,
                action,
            };
            let size = button.size();
            if used > 0 && used + size > usize::from(self.width) {
                self.items.push(Item::Buttons(std::mem::take(&mut line)));
                used = 0;
            }
            used += size + 1;
            line.push(button);
        }
        if !line.is_empty() {
            self.items.push(Item::Buttons(line));
        }
    }

    fn list(&mut self, title: String, range: &Range) {
        if range.count == 0 {
            return;
        }
        self.gap();
        self.items.push(Item::Head(clean(&title)));
        for commit in &range.commits {
            self.items.push(Item::Commit(
                commit.short.clone(),
                clean(&commit.subject),
                clean(&commit.author),
            ));
        }
        let more = range.count.saturating_sub(range.commits.len());
        if more > 0 {
            self.say(&format!("and {more} more"), theme::get().muted);
        }
    }
}

impl Button {
    fn size(&self) -> usize {
        let key = if self.key.is_empty() {
            0
        } else {
            self.key.width() + 3
        };
        self.title.width() + 2 + key
    }
}

fn ago(at: SystemTime) -> String {
    let age = SystemTime::now().duration_since(at).unwrap_or_default();
    match age.as_secs() / 60 {
        0 => "just now".into(),
        m @ 1..60 => format!("{m} min ago"),
        m @ 60..1440 => format!("{} h ago", m / 60),
        m => format!("{} days ago", m / 1440),
    }
}

/// Where the branch stands, in a sentence or two.
fn summary(page: &mut Page, shown: &Snapshot) {
    let p = theme::get();
    let name = match (&shown.branch, &shown.operation) {
        (Some(branch), _) => branch.clone(),
        (
            None,
            Some(Operation {
                branch: Some(b), ..
            }),
        ) => b.clone(),
        (None, _) => {
            let at = shown.head.as_deref().and_then(|h| h.get(..8));
            format!("No branch, at {}", at.unwrap_or("nothing"))
        }
    };
    page.items.push(Item::Head(format!("⎇ {}", clean(&name))));
    let text = match (&shown.upstream, &shown.branch) {
        (_, None) => None,
        (None, _) if shown.head.is_none() => Some("No commit yet".into()),
        (None, _) if shown.remotes.is_empty() => Some("This repository has no remote".into()),
        (None, _) => Some("Not published. It follows no remote branch".into()),
        (Some(up), _) if up.tracking.is_none() => Some(format!(
            "Follows {}, which has no copy here to compare with",
            place(up)
        )),
        (Some(up), _) if up.tip.is_none() => {
            Some(format!("{} is gone, or was never fetched", place(up)))
        }
        (Some(up), _) => {
            let place = place(up);
            Some(match (shown.ahead, shown.incoming.count) {
                _ if shown.central() && shown.rewritten() => format!(
                    "{place} still has {} from before they were rewritten here",
                    commits(shown.lost.count)
                ),
                (0, 0) => format!("Even with {place}"),
                (a, 0) => format!("{} ahead of {place}", commits(a)),
                (0, b) => format!("{} behind {place}", commits(b)),
                (a, b) => format!("Went apart from {place}: ↑{a} here, ↓{b} there"),
            })
        }
    };
    if let Some(text) = text {
        let ink = if shown.apart() { p.gold } else { p.text };
        page.say(&text, ink);
    }
    if !shown.changed.is_empty() && shown.operation.is_none() {
        let text = format!(
            "{} with changes that are not committed",
            files(shown.changed.len())
        );
        page.say(&text, p.gold);
    }
    if let Some(at) = shown.fetched.filter(|_| !shown.remotes.is_empty()) {
        page.say(&format!("Fetched {}", ago(at)), p.muted);
    }
}

fn actions(page: &mut Page, shown: &Snapshot) {
    let mut all = vec![];
    if shown.operation.is_some() {
        return;
    }
    let act = |a: fn(usize) -> BranchAction| Action::Branch(a(page.tab));
    let (out, into) = (shown.outgoing.count, shown.incoming.count);
    let known = shown.known_upstream().is_some();
    let push = act(BranchAction::Push);
    let force = act(BranchAction::Force);
    let rewritten = shown.rewritten();
    if rewritten {
        all.push((&key::FORCE, "Force push…".into(), true, force));
    }
    if known && into > 0 {
        let title = if shown.apart() {
            "Pull…".into()
        } else {
            format!("Pull {into}")
        };
        let own = rewritten && shown.central();
        all.push((&key::PULL, title, !own, act(BranchAction::Pull)));
    }
    match &shown.destination {
        Destination::To(to) if to.tip.is_none() && shown.head.is_some() => {
            all.push((&key::PUSH, format!("Publish to {}", to.label()), true, push));
        }
        Destination::Choose(_) if shown.head.is_some() => {
            all.push((&key::PUSH, "Push to…".into(), true, push));
        }
        Destination::To(to) if out > 0 && shown.lost.count == 0 => {
            all.push((
                &key::PUSH,
                format!("Push {out} to {}", to.label()),
                true,
                push,
            ));
        }
        Destination::To(_) if out > 0 && !rewritten => {
            all.push((&key::FORCE, "Force push…".into(), false, force));
        }
        _ => {}
    }
    if known {
        all.push((&key::SYNC, "Sync".into(), false, act(BranchAction::Sync)));
    }
    if !shown.remotes.is_empty() {
        all.push((&key::FETCH, "Fetch".into(), false, act(BranchAction::Fetch)));
    }
    all.push((
        &key::SWITCH,
        "Switch…".into(),
        false,
        act(BranchAction::Switch),
    ));
    page.buttons(all);
}

fn waiting(page: &mut Page, shown: &Snapshot, desk: &Desk) {
    let p = theme::get();
    if let Some(operation) = &shown.operation {
        page.gap();
        page.say(&operation.title(), p.gold);
        if let Some(at) = &operation.at {
            let what = if operation.editing {
                "Stopped to change"
            } else {
                "Stopped at"
            };
            page.say(&format!("{what} {at}"), p.text);
        }
        if operation.kind == Kind::Rebase {
            let [base, own] = &operation.sides;
            let text = format!("In its conflicts {base} is the new base and {own} your commit.");
            page.say(&text, p.muted);
        }
        let ready = shown.conflicts.is_empty();
        let tab = page.tab;
        let step = |step| Action::Branch(BranchAction::Go(tab, step));
        let mut all = vec![(
            &key::CONTINUE,
            "Continue".to_owned(),
            ready,
            step(Step::Continue),
        )];
        if operation.kind == Kind::Merge && ready {
            let write = page.act(BranchAction::Commit);
            all.push((
                &crate::app::command::commit::OPEN,
                "Write its message".into(),
                false,
                write,
            ));
        }
        if operation.kind != Kind::Merge {
            all.push((&key::SKIP, "Skip…".into(), false, step(Step::Skip)));
        }
        all.push((&key::ABORT, "Abort…".into(), false, step(Step::Abort)));
        page.buttons(all);
    }
    if shown.conflicts.is_empty() {
        return;
    }
    page.gap();
    let title = format!("{} in conflict", files(shown.conflicts.len()));
    page.items.push(Item::Head(title));
    if page.app.hands.takes_work() {
        let action = Action::Hand(HandAction::Conflicts(page.tab));
        page.buttons(vec![(
            &hand::CONFLICTS,
            "Hand to an agent…".into(),
            false,
            action,
        )]);
    }
    let selected = desk.file();
    for (i, file) in shown.conflicts.iter().enumerate() {
        let name = clean(&file.path.to_string_lossy());
        let what = clean(&file.describe(&shown.sides));
        page.items.push(Item::File(i, name, what));
        if selected != Some(i) {
            continue;
        }
        let tab = page.tab;
        let side = |side: Side| {
            let name = tree::fit(&clean(&shown.sides[side as usize]), 28);
            let title = if file.has(side) {
                format!("Take {name}")
            } else {
                format!("Delete, as {name}")
            };
            (title, Action::Branch(BranchAction::Take(tab, side)))
        };
        let (first, second) = (side(Side::First), side(Side::Second));
        let mut all = vec![];
        if file.has(Side::First) || file.has(Side::Second) {
            all.push((&key::FIRST, first.0, false, first.1));
            all.push((&key::SECOND, second.0, false, second.1));
        }
        let open = page.act(BranchAction::File);
        all.push((
            &crate::app::command::view::ENTER,
            "Open".into(),
            false,
            open,
        ));
        let done = page.act(BranchAction::Resolve);
        all.push((&key::RESOLVE, "Mark resolved".into(), false, done));
        page.buttons(all);
    }
}

fn based(page: &mut Page, shown: &Snapshot) {
    let p = theme::get();
    if shown.branch.is_none() || shown.head.is_none() || shown.operation.is_some() {
        return;
    }
    page.gap();
    let mut all = vec![];
    if let Some(gone) = &shown.missing {
        let name = crate::branch::short(gone);
        page.say(
            &format!("{name}, the branch chosen to compare with, is gone"),
            p.gold,
        );
    }
    match &shown.base {
        Some(base) => {
            let text = match (base.ours.count, base.new.count) {
                (0, 0) => format!("Even with the base branch {}", base.name()),
                (a, 0) => format!("{} since {}", commits(a), base.name()),
                (a, b) => format!("{} since {}, which has {b} new", commits(a), base.name()),
            };
            page.say(&text, p.text);
            if base.remote.is_some() || base.new.count > 0 {
                let title = format!("Rebase on {}…", base.name());
                all.push((&key::REBASE, title, false, page.act(BranchAction::Rebase)));
            }
        }
        None => page.say("There is no base branch to compare with", p.muted),
    }
    let compare = page.act(BranchAction::Compare);
    all.push((&key::COMPARE, "Compare with…".into(), false, compare));
    page.buttons(all);
}

fn build(page: &mut Page, desk: &Desk) {
    let p = theme::get();
    let shown = match &desk.shown {
        None => return page.say("Reading the repository…", p.muted),
        Some(Err(error)) => return page.say(error, p.red),
        Some(Ok(shown)) => shown,
    };
    summary(page, shown);
    if let Some(run) = &desk.run {
        let text = if run.stopping() {
            "Stopping…".to_owned()
        } else {
            format!("{}…", run.task.doing())
        };
        page.say(&text, p.blue);
        let stop = page.act(BranchAction::Stop);
        page.buttons(vec![(&key::END, "Cancel".into(), true, stop)]);
    } else {
        if let Some(why) = &desk.unfetched {
            page.say(&format!("Fetching by itself failed. {why}"), p.gold);
        }
        if let Some(report) = &desk.report {
            match report {
                Report::Done(text) => page.say(&format!("✓ {text}"), p.mint),
                Report::Wait(text) => page.say(text, p.gold),
                Report::Failed(text) => page.say(text, p.red),
            }
            let dismiss = page.act(BranchAction::Dismiss);
            let mut all = vec![(&key::END, "Dismiss".into(), false, dismiss)];
            if !desk.output.is_empty() {
                let copy = page.act(BranchAction::Copy);
                all.push((&key::COPY, "Copy output".into(), false, copy));
            }
            if desk.refused().is_some() && page.app.hands.takes_work() {
                let action = Action::Hand(HandAction::Git(page.tab));
                all.push((&hand::GIT, "Hand to an agent…".into(), false, action));
            }
            page.buttons(all);
        }
        actions(page, shown);
    }
    // Where Git waits for the user, its words come after what there is to do.
    let below = desk.run.is_none() && matches!(desk.report, Some(Report::Wait(_)));
    let output = |page: &mut Page| {
        for line in &desk.output {
            page.say(line, p.muted);
        }
    };
    if !below {
        output(page);
    }
    if desk.run.is_some() {
        return;
    }
    waiting(page, shown, desk);
    if shown.operation.is_none() {
        let to = match &shown.destination {
            Destination::To(to) => format!("To push to {}", to.label()),
            _ => "On no remote yet".into(),
        };
        page.list(format!("{to} · {}", shown.outgoing.count), &shown.outgoing);
        if let Some(up) = shown.known_upstream() {
            let what = if shown.central() && shown.rewritten() {
                "Old commits on"
            } else {
                "To pull from"
            };
            let title = format!("{what} {} · {}", place(up), shown.incoming.count);
            page.list(title, &shown.incoming);
        }
        if !shown.central()
            && let Some(to) = shown.target()
        {
            let title = format!("Only on {} · {}", to.label(), shown.lost.count);
            page.list(title, &shown.lost);
        }
        based(page, shown);
    }
    if below && !desk.output.is_empty() {
        page.gap();
        page.items.push(Item::Head("Output of Git".into()));
        output(page);
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, a: Rect) {
    let p = theme::get();
    let Some(desk) = desk_at(app, index) else {
        return;
    };
    let mut page = Page {
        app,
        tab: index,
        width: a.width,
        items: vec![],
    };
    build(&mut page, desk);
    let items = page.items;
    let height = usize::from(a.height);
    desk.last.set(items.len().saturating_sub(height));
    let selected = desk.file();
    let place = |i: &Item| matches!(i, Item::File(n, ..) if Some(*n) == selected);
    if desk.follow.take()
        && let Some(at) = items.iter().position(place)
    {
        // The buttons of the file are below it.
        let end = at + 3;
        let top = desk.top.get();
        desk.top.set(top.min(at).max(end.saturating_sub(height)));
    }
    let top = desk.top.get().min(desk.last.get());
    for (line, item) in a.rows().zip(items.iter().skip(top)) {
        match item {
            Item::Text(text, ink) => row(f, line, 0, text.as_str().fg(*ink)),
            Item::Head(text) => {
                let text = tree::fit(text, line.width);
                row(f, line, 0, text.fg(p.mint).bold());
            }
            Item::Buttons(all) => {
                let mut x = 0;
                for button in all {
                    let size = (button.size() as u16).min(line.width.saturating_sub(x));
                    let area = cut(strip(line, 0), x, size);
                    let title = tree::fit(&button.title, size.saturating_sub(2));
                    layout.shortcut(f, area, &button.key, &title, button.main, button.action);
                    x += size + 1;
                }
            }
            Item::Commit(short, subject, author) => {
                let author = if line.width >= 60 {
                    tree::fit(author, 20)
                } else {
                    String::new()
                };
                let end = author.width() as u16;
                let start = short.width() as u16 + 3;
                let room = line.width.saturating_sub(start + end + 1);
                let parts = vec![
                    format!("  {short} ").fg(p.blue),
                    tree::fit(subject, room).fg(p.text),
                ];
                row(f, line, 0, Line::from(parts));
                row(f, line, 0, Line::from(author.fg(p.muted)).right_aligned());
            }
            Item::File(i, name, what) => {
                let chosen = Some(*i) == selected;
                if chosen {
                    paint(f, line, p.selected);
                }
                let what = tree::fit(what, line.width / 2);
                let room = line.width.saturating_sub(what.width() as u16 + 3);
                let mark = if chosen { "› " } else { "  " };
                let parts = vec![mark.fg(p.mint), tree::fit(name, room).fg(p.text)];
                row(f, line, 0, Line::from(parts));
                row(f, line, 0, Line::from(what.fg(p.red)).right_aligned());
                layout.add(line, Action::Branch(BranchAction::Select(index, *i)));
            }
        }
    }
}
