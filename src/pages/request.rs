//! One pull request: what it is, what its merge waits for, the checks, the
//! threads with their code and the comments.
use super::{Page, issues::ago};
use crate::{
    Action, App,
    app::{ForgeAction, HandAction, RequestAction, WorktreeAction, forge::Target},
    forge::requests::{Detail, Place, tag},
    sessions::clean,
    ui::{
        Layout, cut,
        document::{Document, Ink},
        inset,
    },
};
use ratatui::{Frame, layout::Rect};
use subline_forge::{
    Change, Pull,
    change::{Outcome, Review},
    clock,
    pull::{Gate, Job, Remark, Thread, duration},
};

/// Parts that open and close by themselves.
const PASSED: u64 = 1;
const RESOLVED: u64 = 2;

fn act(action: RequestAction) -> Action {
    Action::Request(action)
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, crumb: Rect) -> Rect {
    let own = app.current().tabs[index].page == Page::Pull;
    let Some(address) = app.request_at(index) else {
        return crumb;
    };
    // The summary of a worktree has the address before the details arrive.
    let action = if own {
        Action::Forge(ForgeAction::Open(Target::Pull))
    } else if app.forge.requests.pull(&address).is_some() {
        act(RequestAction::Browser(index))
    } else {
        return crumb;
    };
    let title = if crumb.width >= 40 {
        "Open in browser"
    } else {
        "Browser"
    };
    let width = title.len() as u16 + 2;
    let start = crumb.width.saturating_sub(width);
    layout.button(f, cut(crumb, start, width), title, true, action);
    cut(crumb, 0, start)
}

fn describe(text: &mut Document, change: &Change, sign: char, size: &str) {
    let title = format!("{sign}{}  {}", change.number, change.title);
    text.add(&title, Ink::Title);
    let from = match &change.source {
        Some(source) if *source != change.repo => format!("{source}:{}", change.branch),
        _ => change.branch.clone(),
    };
    let (state, author) = (change.state.word(), &change.author);
    let line = format!("{state} · by {author} · {from} → {}{size}", change.base);
    text.add(&line, Ink::Muted);
}

fn checks(text: &mut Document, change: &Change) {
    let ink = match change.checks.outcome {
        Some(Outcome::Failed) => Ink::Bad,
        Some(Outcome::Pending) => Ink::Warning,
        Some(Outcome::Passed) => Ink::Good,
        None => Ink::Muted,
    };
    text.add(&format!("Checks    {}", change.checks.describe()), ink);
}

fn review(text: &mut Document, change: &Change) {
    let ink = match change.review {
        Review::Approved => Ink::Good,
        Review::ChangesRequested => Ink::Warning,
        Review::None | Review::Required => Ink::Muted,
    };
    text.add(&format!("Review    {}", change.review.word()), ink);
    if change.unresolved > 0 {
        let line = format!("Threads   {} unresolved", change.unresolved);
        text.add(&line, Ink::Warning);
    }
}

/// What the marks know, until the rest arrives.
fn summary(text: &mut Document, change: &Change, sign: char) {
    describe(text, change, sign, "");
    if !change.state.is_open() {
        return;
    }
    text.blank();
    if change.conflict == Some(true) {
        text.add(&format!("Conflicts with {}", change.base), Ink::Bad);
    }
    checks(text, change);
    for (i, check) in change.checks.failing.iter().enumerate() {
        let action = Action::Forge(ForgeAction::Open(Target::Check(i)));
        let line = format!("  × {}", check.name);
        if check.url.is_empty() {
            text.add(&line, Ink::Bad);
        } else {
            text.link(&line, Ink::Bad, action);
        }
    }
    review(text, change);
}

/// A run with several failed jobs, which can start again together.
pub fn failed_run(pull: &Pull) -> Option<(String, u64, Vec<String>)> {
    if !pull.rights.rerun {
        return None;
    }
    let failed = || pull.jobs.iter().filter(|j| j.reruns());
    let failed = || failed().filter(|j| j.outcome == Outcome::Failed);
    let runs = failed().filter_map(|j| j.handle.as_ref());
    let mut runs = runs.filter_map(|h| Some((&h.repo, h.run?)));
    runs.find_map(|(repo, run)| {
        let same = failed().filter(|j| {
            let handle = j.handle.as_ref();
            handle.is_some_and(|h| h.repo == *repo && h.run == Some(run))
        });
        let names: Vec<_> = same.map(|j| j.name.clone()).collect();
        (names.len() > 1).then(|| (repo.clone(), run, names))
    })
}

fn mark(outcome: Outcome) -> (&'static str, Ink) {
    match outcome {
        Outcome::Failed => ("×", Ink::Bad),
        Outcome::Pending => ("•", Ink::Warning),
        Outcome::Passed => ("✓", Ink::Good),
    }
}

/// How long something took, or takes so far.
fn time(started: Option<u64>, ended: Option<u64>) -> String {
    match (started, ended) {
        (Some(from), Some(to)) => format!("  {}", duration(to.saturating_sub(from))),
        (Some(from), None) => format!("  {}", duration(clock::now().saturating_sub(from))),
        _ => String::new(),
    }
}

/// The server of a web address as `text::address` writes it.
fn host(url: &str) -> Option<&str> {
    let place = url.split('/').nth(2)?;
    place.rsplit('@').next().filter(|h| !h.is_empty())
}

struct Writer<'a> {
    text: Document,
    detail: &'a Detail,
    index: usize,
    /// Whether an agent can get the failed checks, and the comments.
    hands: (bool, bool),
}

impl Writer<'_> {
    fn turned(&self, part: u64) -> bool {
        self.detail.turned.contains(&part)
    }

    /// Long texts keep their lines until they change.
    fn body(&mut self, body: &str, ink: Ink) {
        let key = (tag(body), self.text.width());
        let mut kept = self.detail.wrapped.borrow_mut();
        let rows = kept
            .entry(key)
            .or_insert_with(|| std::rc::Rc::new(self.text.wrapped(body)));
        self.text.rows(rows, ink);
    }

    /// A line that opens and closes what follows.
    fn fold(&mut self, name: &str, part: u64, open: bool) {
        let mark = if open { "▾" } else { "▸" };
        let action = act(RequestAction::Turn(self.index, part));
        self.text
            .link(&format!("  {mark} {name}"), Ink::Muted, action);
    }

    fn job(&mut self, job: &Job) {
        let (symbol, ink) = mark(job.outcome);
        let id = tag(&job.id);
        let mut line = format!("  {symbol} {}", job.name);
        if job.outcome != Outcome::Passed || job.word != "success" {
            line += &format!("  {}", job.word);
        }
        line += &time(job.started, job.ended);
        if job.required {
            line += "  required";
        }
        // Another program chose this address, and Browser leads there.
        if job.handle.is_none()
            && let Some(host) = host(&job.url)
        {
            line += &format!("  on {host}");
        }
        if job.steps.is_empty() {
            self.text.add(&line, ink);
        } else {
            let action = act(RequestAction::Turn(self.index, id));
            self.text.link(&line, ink, action);
        }
        let all = self.turned(id);
        for step in &job.steps {
            if all || job.outcome != Outcome::Passed && step.outcome != Outcome::Passed {
                // One that has not begun says nothing yet.
                if step.outcome == Outcome::Pending && step.started.is_none() && !all {
                    continue;
                }
                let (symbol, ink) = mark(step.outcome);
                let took = time(step.started, step.ended);
                let skipped = step.outcome == Outcome::Passed && step.word == "skipped";
                let (symbol, ink, took) = match skipped {
                    true => ("–", Ink::Muted, "  skipped".into()),
                    false => (symbol, ink, took),
                };
                let ink = if ink == Ink::Good { Ink::Muted } else { ink };
                self.text
                    .add(&format!("      {symbol} {}{took}", step.name), ink);
            }
        }
        if job.outcome == Outcome::Passed && !all {
            return;
        }
        if job.more_steps > 0 {
            let line = format!(
                "      {} more steps are only in the browser",
                job.more_steps
            );
            self.text.add(&line, Ink::Warning);
        }
        let mut buttons = vec![];
        if job.has_log() {
            buttons.push(("Log", false, act(RequestAction::Log(self.index, id))));
        }
        if job.reruns() && self.detail.pull.as_ref().is_some_and(|p| p.rights.rerun) {
            let again = act(RequestAction::Rerun(self.index, id));
            buttons.push(("Run again…", false, again));
        }
        if !job.url.is_empty() {
            buttons.push(("Browser", false, act(RequestAction::Web(self.index, id))));
        }
        self.text.buttons(6, &buttons);
    }

    fn jobs(&mut self, pull: &Pull) {
        checks(&mut self.text, &pull.change);
        let (passed, others): (Vec<_>, Vec<_>) =
            pull.jobs.iter().partition(|j| j.outcome == Outcome::Passed);
        for job in others {
            self.job(job);
        }
        if failed_run(pull).is_some() {
            let again = act(RequestAction::RerunFailed(self.index));
            self.text
                .buttons(2, &[("Run all failed jobs again…", false, again)]);
        }
        if self.hands.0 {
            let hand = Action::Hand(HandAction::Checks(self.index));
            self.text.buttons(2, &[("Hand to an agent…", false, hand)]);
        }
        if !passed.is_empty() {
            let open = self.turned(PASSED);
            self.fold(&format!("{} passed", passed.len()), PASSED, open);
            for job in passed.into_iter().filter(|_| open) {
                self.job(job);
            }
        }
        if pull.more_jobs > 0 {
            let line = format!("  {} more are only in the browser", pull.more_jobs);
            self.text.add(&line, Ink::Warning);
        }
    }

    fn remark(&mut self, remark: &Remark) {
        let verdict = match remark.verdict {
            Some(Review::Approved) => " approved",
            Some(Review::ChangesRequested) => " requested changes",
            _ => "",
        };
        let ink = if remark.verdict == Some(Review::ChangesRequested) {
            Ink::Warning
        } else {
            Ink::Good
        };
        let line = format!("{}{verdict} · {}", remark.author, ago(remark.at));
        self.text.add(&line, ink);
        if !remark.body.is_empty() {
            self.body(&remark.body, Ink::Text);
        }
    }

    fn thread(&mut self, thread: &Thread) {
        self.text.blank();
        let mut place = where_is(thread);
        if thread.outdated {
            place += " · the code has changed since";
        }
        if let Some(name) = thread.resolved_by.as_ref().filter(|_| thread.resolved) {
            place += &format!(" · resolved by {name}");
        }
        self.text.add(&place, Ink::Link);
        for line in &thread.code {
            let ink = match line.as_bytes().first() {
                Some(b'+') => Ink::Good,
                Some(b'-') => Ink::Bad,
                _ => Ink::Muted,
            };
            self.text.code(line, ink);
        }
        if thread.hidden > 0 {
            let line = format!("{} older comments are only in the browser", thread.hidden);
            self.text.add(&line, Ink::Warning);
        }
        for remark in &thread.remarks {
            self.remark(remark);
        }
        let id = tag(&thread.id);
        let mut buttons = vec![];
        if thread.can_reply {
            buttons.push(("Reply…", false, act(RequestAction::Reply(self.index, id))));
        }
        if thread.can_resolve {
            let next = !thread.resolved;
            let title = if next { "Resolve" } else { "Open again" };
            let action = act(RequestAction::Resolve(self.index, id, next));
            buttons.push((title, false, action));
        }
        self.text.buttons(0, &buttons);
    }

    fn threads(&mut self, pull: &Pull) {
        let (resolved, open): (Vec<_>, Vec<_>) = pull.threads.iter().partition(|t| t.resolved);
        if pull.more_threads {
            self.text
                .add("Older threads are only in the browser", Ink::Warning);
        }
        if self.hands.1 {
            let hand = Action::Hand(HandAction::Comments(self.index));
            let title = "Hand comments to an agent…";
            self.text.buttons(0, &[(title, false, hand)]);
        }
        for thread in open {
            self.thread(thread);
        }
        if !resolved.is_empty() {
            self.text.blank();
            let open = self.turned(RESOLVED);
            let n = resolved.len();
            let name = format!("{n} resolved {}", if n == 1 { "thread" } else { "threads" });
            self.fold(&name, RESOLVED, open);
            for thread in resolved.into_iter().filter(|_| open) {
                self.thread(thread);
            }
        }
    }

    fn merge(&mut self, pull: &Pull) {
        let merge = &pull.merge;
        if merge.waiting {
            let line = if merge.queued {
                "Merge     in the queue"
            } else {
                "Merge     by itself, once nothing is missing"
            };
            self.text.add(line, Ink::Good);
        }
        match merge.gate {
            Gate::Open if !merge.waiting => {
                self.text.add("Merge     nothing is missing", Ink::Good)
            }
            Gate::Open => {}
            Gate::Unknown => {
                let line = "Merge     the service is still checking";
                self.text.add(line, Ink::Muted);
            }
            Gate::Shut => {
                self.text.add("Merge     waits for", Ink::Warning);
                for need in &merge.needs {
                    self.text.add(&format!("  · {need}"), Ink::Warning);
                }
            }
        }
    }
}

fn where_is(thread: &Thread) -> String {
    match (&thread.path, thread.line) {
        (Some(path), Some(line)) => format!("{}:{line}", clean(path)),
        (Some(path), None) => clean(path),
        _ => "On the whole pull request".into(),
    }
}

/// What a reply answers, for the dialog: the code and the last words.
pub fn context(thread: &Thread) -> Vec<String> {
    let mut lines = vec![where_is(thread)];
    lines.extend(thread.code.last().map(|c| clean(c)));
    if let Some(last) = thread.remarks.last() {
        let first = last.body.lines().next().unwrap_or("");
        lines.push(format!("{}: {}", last.author, clean(first)));
    }
    lines
}

/// The buttons for what the user may do with it now.
fn buttons(app: &App, index: usize, pull: &Pull) -> Vec<(&'static str, bool, Action)> {
    let merge = &pull.merge;
    let mut all = vec![("Files", true, act(RequestAction::Files(index)))];
    if pull.rights.comment {
        all.push(("Comment…", false, act(RequestAction::Comment(index))));
    }
    if !merge.methods.is_empty() {
        if merge.waiting {
            let action = act(RequestAction::CancelAuto(index));
            all.push(("Stop the merge…", false, action));
        } else if merge.gate != Gate::Shut {
            let on = merge.gate == Gate::Open;
            all.push(("Merge…", on, act(RequestAction::Merge(index))));
        } else if merge.auto {
            let action = act(RequestAction::Merge(index));
            all.push(("Merge when ready…", false, action));
        }
    }
    for (may, name, action) in [
        (
            pull.rights.ready,
            "Mark ready…",
            RequestAction::Ready(index),
        ),
        (pull.rights.close, "Close…", RequestAction::Close(index)),
        (pull.rights.reopen, "Reopen…", RequestAction::Reopen(index)),
    ] {
        if may {
            all.push((name, false, act(action)));
        }
    }
    let address = app.request_at(index);
    let tree = address.and_then(|a| app.holder_of(&a));
    let own = app.current().tabs[index].page == Page::Pull;
    let there = act(RequestAction::Worktree(index));
    match tree {
        Some(_) if !own => all.push(("Go to its worktree", false, there)),
        None if pull.change.state.is_open() => all.push(("New worktree", false, there)),
        _ => {}
    }
    all
}

fn write(app: &App, index: usize, width: u16) -> Document {
    let mut text = Document::new(width);
    let tree = &app.current().tree;
    let own = app.current().tabs[index].page == Page::Pull;
    let known = app.forge.pulls.projects.get(&tree.project).filter(|_| own);
    let checked = known.and_then(|p| p.checked);
    let address = app.request_at(index);
    let sign = address.as_ref().map_or('#', |a| a.repo.kind.sign());
    let detail = address
        .as_ref()
        .and_then(|a| app.forge.requests.details.get(a));
    let pull = detail.and_then(|d| d.pull.as_ref());
    let problem = detail.and_then(|d| d.problem.as_ref());
    let problem = problem.or_else(|| known.and_then(|p| p.problem.as_ref()));
    let change = known.and_then(|p| p.changes.get(&tree.root));
    match (pull, change) {
        (Some(pull), _) => {
            let size = match (pull.added, pull.removed, pull.files) {
                (Some(added), Some(removed), Some(files)) => {
                    let word = if files == 1 { "file" } else { "files" };
                    format!(" · +{added} −{removed} in {files} {word}")
                }
                _ => String::new(),
            };
            describe(&mut text, &pull.change, sign, &size);
        }
        (None, Some(change)) => summary(&mut text, change, sign),
        (None, None) if checked.is_some() => {
            let branch = clean(&tree.branch);
            text.add(&format!("No pull request for {branch}"), Ink::Text);
            let create = act(RequestAction::Create);
            let mut buttons = vec![("Create a pull request…", true, create)];
            if (crate::app::command::instructions::DRAFT_PULL.available)(app) {
                buttons.push(("Draft it…", false, Action::Hand(HandAction::DraftPull)));
            }
            text.buttons(0, &buttons);
        }
        (None, None) if problem.is_none() => text.add("Asking the service…", Ink::Muted),
        (None, None) => {}
    }
    if let Some(pull) = pull {
        text.buttons(0, &buttons(app, index, pull));
        let done = app.request_at(index).and_then(|a| app.holder_of(&a));
        if let Some(i) = done.filter(|i| app.is_finished(*i, pull)) {
            text.add("Its worktree is no longer needed", Ink::Good);
            let remove = Action::Worktrees(WorktreeAction::Remove(i));
            text.buttons(0, &[("Remove worktree…", true, remove)]);
        }
    }
    // What was created here is reported until the page has a number.
    let place = app.place(index);
    let new = Place::New(tree.root.clone());
    let places = [Some(&place), (own && place != new).then_some(&new)];
    for place in places.into_iter().flatten() {
        if let Some(doing) = app.forge.requests.running(place) {
            text.add(&format!("{doing}…"), Ink::Warning);
        } else if let Some(report) = app.forge.requests.reports.get(place) {
            let ink = if report.good { Ink::Good } else { Ink::Bad };
            text.add(&report.text, ink);
            if !report.good {
                let dismiss = act(RequestAction::Dismiss(index));
                text.buttons(0, &[("Dismiss", false, dismiss)]);
            }
        }
    }
    if let Some(problem) = problem {
        text.blank();
        text.add(&problem.message(), Ink::Bad);
        if let Some(fix) = problem.fix() {
            text.add(&format!("Run {fix}"), Ink::Warning);
        }
    }
    if let Some((detail, pull)) = detail.zip(pull) {
        let mut page = Writer {
            text,
            detail,
            index,
            hands: (app.can_hand_checks(index), app.can_hand_comments(index)),
        };
        page.text.blank();
        if pull.change.state.is_open() {
            page.merge(pull);
        }
        page.jobs(pull);
        if pull.change.state.is_open() {
            review(&mut page.text, &pull.change);
        }
        page.threads(pull);
        page.text.blank();
        page.text.add("Description", Ink::Title);
        if pull.body.is_empty() {
            page.text.add("None", Ink::Muted);
        } else {
            page.body(&pull.body, Ink::Text);
        }
        if pull.more_remarks {
            page.text.blank();
            page.text
                .add("Older comments are only in the browser", Ink::Warning);
        }
        for remark in &pull.remarks {
            page.text.blank();
            page.remark(remark);
        }
        text = page.text;
    }
    let at = detail.and_then(|d| d.checked).or(checked);
    if let Some(at) = at {
        text.blank();
        text.add(&format!("Checked {}", ago(at)), Ink::Muted);
    }
    if own {
        text.blank();
        text.add("Links", Ink::Title);
        let links = app.forge.pulls.links.get(&tree.root);
        for (i, link) in links.into_iter().flatten().enumerate() {
            let line = format!("{}  {}", link.label(), link.word());
            text.link(&line, Ink::Link, app.link_action(i, link));
            text.remove(Action::Forge(ForgeAction::Unlink(i)));
        }
        let add = Action::Forge(ForgeAction::AddLink);
        text.link("+ Link an issue or PR", Ink::Good, add);
        let list = act(RequestAction::List);
        text.link("All pull requests of the project", Ink::Link, list);
    }
    text
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let area = inset(area, 1, 0);
    let active = app.current().active == Some(index) && !app.focus_right;
    let mut text = write(app, index, area.width);
    text.cursor = app.forge.requests.cursor.filter(|_| active);
    text.draw(f, layout, area, app.current().tabs[index].top);
}

fn pane(app: &App, index: usize) -> Option<Rect> {
    let mut panes = app.layout.geometry.panes.iter();
    let pane = panes.find(|p| p.tab == index)?;
    Some(inset(pane.body(), 1, 0))
}

pub fn scroll(app: &mut App, index: usize, height: u16, delta: i32) {
    let Some(area) = pane(app, index) else {
        return;
    };
    let text = write(app, index, area.width);
    let tab = &mut app.current_mut().tabs[index];
    let top = text.top(tab.top, height);
    tab.top = text.top(top.saturating_add_signed(delta as isize), height);
}

/// The rows on screen of each pull request, to find them again after a change.
pub struct Held(Vec<(usize, Rect, usize, Document)>);

pub fn hold(app: &App) -> Held {
    let Some(w) = app.trees.get(app.selected) else {
        return Held(vec![]);
    };
    let panes = app.layout.geometry.panes.iter().filter_map(|p| {
        let tab = w.tabs.get(p.tab)?;
        // At the top the news is what the user wants to see.
        let shows = matches!(tab.page, Page::Pull | Page::Request(_)) && tab.top > 0;
        let area = pane(app, p.tab).filter(|_| shows)?;
        let text = write(app, p.tab, area.width);
        Some((p.tab, area, text.top(tab.top, area.height), text))
    });
    Held(panes.collect())
}

impl Held {
    /// Scroll so that the first row that is still there stays where it was.
    pub fn restore(self, app: &mut App) {
        for (index, area, top, old) in self.0 {
            let new = write(app, index, area.width);
            let shown = old.rows.iter().enumerate().skip(top);
            let mut shown = shown.take(usize::from(area.height));
            let place = shown.find_map(|(i, row)| {
                if row.text.trim().is_empty() && row.buttons.is_empty() {
                    return None;
                }
                let once = |all: &Document| {
                    let mut found = all.rows.iter().enumerate().filter(|(_, r)| *r == row);
                    let first = found.next()?.0;
                    found.next().is_none().then_some(first)
                };
                once(&old)?;
                Some((once(&new)? + top).saturating_sub(i))
            });
            let tab = &mut app.current_mut().tabs[index];
            tab.top = new.top(place.unwrap_or(top), area.height);
        }
    }
}

/// Rows that ↑ and ↓ move when no button is near.
const STRIDE: usize = 3;

/// Go to the next button, or move the text when there is none on screen.
pub fn step(app: &mut App, index: usize, delta: i32) {
    let Some(area) = pane(app, index) else {
        return;
    };
    let text = write(app, index, area.width);
    let height = usize::from(area.height);
    let top = text.top(app.current().tabs[index].top, area.height);
    let stops = text.stops();
    let seen = |row: usize| (top..top + height).contains(&row);
    let cursor = app.forge.requests.cursor;
    let at = stops
        .iter()
        .position(|(row, action)| Some(*action) == cursor && seen(*row));
    let next = match (at, delta > 0) {
        (Some(at), true) => Some(at + 1),
        (Some(at), false) => at.checked_sub(1),
        (None, true) => stops.iter().position(|(row, _)| *row >= top),
        (None, false) => stops.iter().rposition(|(row, _)| *row < top + height),
    };
    let next = next.and_then(|i| stops.get(i));
    let near = |row: usize| row + STRIDE >= top && row < top + height + STRIDE;
    let new = match next {
        Some((row, action)) if near(*row) => {
            app.forge.requests.cursor = Some(*action);
            let last = top.max((row + 1).saturating_sub(height));
            last.min(*row)
        }
        _ if delta > 0 => top + STRIDE,
        _ => top.saturating_sub(STRIDE),
    };
    app.current_mut().tabs[index].top = text.top(new, area.height);
}

/// The button Enter presses, if it is on screen.
pub fn enter(app: &App) -> Option<Action> {
    let index = app.current().active?;
    let area = pane(app, index)?;
    let text = write(app, index, area.width);
    let top = text.top(app.current().tabs[index].top, area.height);
    let cursor = app.forge.requests.cursor?;
    let mut stops = text.stops().into_iter();
    let shown = top..top + usize::from(area.height);
    stops.find_map(|(row, action)| (action == cursor && shown.contains(&row)).then_some(action))
}
