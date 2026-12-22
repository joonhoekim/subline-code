//! One list of everywhere the user can go in this window and everything it can
//! do. It opens with the places they were at, the previous one first.
use crate::{
    Action, App, Page,
    app::{Command, HelpRow, SessionAction, ViewAction, command, commands},
    overlay::{Flow, Overlay},
    quick_open,
    sessions::{Session, clean},
    theme, tree,
    ui::{self, ClearOverlay, Layout, cut, inset, row, strip},
    widgets::{Edit, List, Query, TextField, highlight},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use std::path::{Path, PathBuf};
use subline_forge::link::What;
use subline_terminal_proto::activity::State;
use unicode_width::UnicodeWidthStr;

const QUERY: usize = 256;
/// Places kept for the window's lifetime.
const PLACES: usize = 60;
/// Of them, how many the empty list starts with.
const RECENT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JumpAction {
    Open,
    /// Go back or forward among the places the user was at.
    Step(isize),
    Row(usize),
    Close,
}

impl JumpAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Open => {
                let dialog = Dialog::open(app);
                app.overlay.open(dialog);
            }
            Self::Step(delta) => app.step_place(delta)?,
            // The dialog itself takes the others.
            Self::Row(_) | Self::Close => {}
        }
        Ok(())
    }
}

/// A worktree and the page that was in front there.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    root: PathBuf,
    page: Option<Page>,
}

/// Where the user was, the latest first, and the commands they chose here.
#[derive(Default)]
pub struct History {
    places: Vec<Place>,
    /// The same places as the user went through them, the oldest first, to go
    /// back and forward.
    trail: Vec<Place>,
    /// Where on the trail the user is.
    at: usize,
    commands: Vec<&'static str>,
}

impl History {
    /// Go on from here. What was ahead is dropped, as in a browser.
    fn walk(&mut self, place: &Place) {
        if self.trail.get(self.at) == Some(place) {
            return;
        }
        if !self.trail.is_empty() {
            self.trail.truncate(self.at + 1);
        }
        self.trail.push(place.clone());
        if self.trail.len() > PLACES {
            self.trail.remove(0);
        }
        self.at = self.trail.len() - 1;
    }
}

fn latest<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if list.first() != Some(&item) {
        list.retain(|old| *old != item);
        list.insert(0, item);
        list.truncate(PLACES);
    }
}

#[derive(Clone)]
enum Goal {
    Place(Place),
    Session(u64),
    Worktree(PathBuf),
    File(PathBuf, PathBuf),
    Web(String),
    Command(&'static Command),
    /// Look for a file with what was typed.
    Files,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Group {
    Recent,
    Waiting,
    Sessions,
    Tabs,
    Worktrees,
    Projects,
    Forge,
    Files,
    Commands,
    More,
}

impl Group {
    fn name(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Waiting => "Waiting for you",
            Self::Sessions => "Sessions",
            Self::Tabs => "Open tabs",
            Self::Worktrees => "Worktrees",
            Self::Projects => "Projects",
            Self::Forge => "Issues and pull requests",
            Self::Files => "Recent files",
            Self::Commands => "Commands",
            Self::More => "Files",
        }
    }
}

struct Entry {
    group: Group,
    label: String,
    detail: String,
    goal: Goal,
    /// How much sooner it comes than others that match as well.
    bonus: i64,
}

/// A score and the entry it belongs to.
type Scored = (i64, usize);

enum Row {
    Heading(Group),
    Entry(usize),
}

pub struct Dialog {
    entries: Vec<Entry>,
    query: TextField,
    rows: Vec<Row>,
    list: List,
}

impl App {
    /// Remember where the user is. Cheap enough for every pass of the loop.
    pub fn note_place(&mut self) {
        let Some(w) = self.trees.get(self.selected) else {
            return;
        };
        let same = |p: &Place| p.root == w.tree.root && p.page.as_ref() == w.page();
        if !self.jump.places.first().is_some_and(same) {
            let place = Place {
                root: w.tree.root.clone(),
                page: w.page().cloned(),
            };
            self.jump.walk(&place);
            latest(&mut self.jump.places, place);
        }
    }

    /// The next place back or forward that is still there.
    fn next_place(&self, delta: isize) -> Option<usize> {
        let there = |at: &usize| {
            let place = &self.jump.trail[*at];
            let w = self.trees.iter().find(|w| w.tree.root == place.root);
            w.is_some_and(|w| match &place.page {
                Some(Page::Terminal(id)) => w.session(*id).is_some(),
                _ => true,
            })
        };
        let steps = std::iter::successors(self.jump.at.checked_add_signed(delta), |at| {
            at.checked_add_signed(delta)
        });
        let count = self.jump.trail.len();
        steps.take_while(|at| *at < count).find(there)
    }

    pub fn can_step(&self, delta: isize) -> bool {
        self.next_place(delta).is_some()
    }

    fn step_place(&mut self, delta: isize) -> Result<(), String> {
        let Some(at) = self.next_place(delta) else {
            return Ok(());
        };
        // Places that are gone lie between, or the user would meet them again.
        self.jump.at = at;
        let Place { root, page } = self.jump.trail[at].clone();
        if page.is_none() {
            self.show_page(&root, None)?;
            return self.act(Action::View(ViewAction::Home)).map(|_| ());
        }
        self.show_page(&root, page)
    }

    fn jump_to(&mut self, goal: Goal, query: &str) -> Result<bool, String> {
        let (root, page) = match goal {
            Goal::Command(command) => {
                latest(&mut self.jump.commands, command.name);
                let action =
                    (command.action)(self).ok_or("This command does not apply here now")?;
                return self.act(action);
            }
            Goal::Files => {
                let dialog = quick_open::Dialog::asking(self, query);
                self.overlay.open(dialog);
                return Ok(true);
            }
            Goal::Web(url) => return self.browse(&url).map(|()| true),
            Goal::Session(id) => return self.act(Action::Sessions(SessionAction::Open(id))),
            Goal::Worktree(root) => (root, None),
            Goal::File(root, path) => (root, Some(Page::File(path))),
            Goal::Place(place) => (place.root, place.page),
        };
        if let Some(Page::Terminal(id)) = page
            && self.trees.iter().any(|w| w.session(id).is_some())
        {
            return self.act(Action::Sessions(SessionAction::Open(id)));
        }
        self.show_page(&root, page)?;
        Ok(true)
    }

    fn show_page(&mut self, root: &Path, page: Option<Page>) -> Result<(), String> {
        let index = self.roots.iter().position(|r| r == root);
        let index = index.ok_or("That worktree is no longer in this window")?;
        if self.selected != index {
            self.switch(index)?;
        }
        match page {
            Some(Page::File(path)) => self.open_file(&path, None),
            Some(page) => {
                self.remember();
                self.current_mut().open(page);
                self.focus_right = false;
                self.load()
            }
            None => Ok(()),
        }
    }
}

/// The project and branch of a worktree, as Workspace shows them.
fn worktree(app: &App, w: &crate::Worktree) -> String {
    let project = ui::label(&w.tree.project);
    let own = app.labels.name(&w.tree.root).map(clean);
    let parts = [Some(project), own, Some(clean(&w.tree.branch))];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let parts = parts.iter().filter(|part| !part.is_empty());
    parts.map(String::as_str).collect::<Vec<_>>().join(" · ")
}

fn waits(session: &Session) -> bool {
    session.activity.state == Some(State::Waiting)
}

fn entries(app: &App) -> Vec<Entry> {
    let places = &app.jump.places;
    let current = |place: &Place| {
        let w = app.trees.get(app.selected);
        w.is_some_and(|w| w.tree.root == place.root && w.page() == place.page.as_ref())
    };
    let recency = |same: &dyn Fn(&Place) -> bool| {
        let at = places.iter().position(same);
        at.map_or(0, |at| 24 - at.min(12) as i64 * 2)
    };
    let tab =
        |root: &Path, page: &Page| recency(&|p| p.root == root && p.page.as_ref() == Some(page));
    let mut entries = vec![];
    let mut add = |group, label, detail, goal, bonus| {
        entries.push(Entry {
            group,
            label,
            detail,
            goal,
            bonus,
        });
    };
    let mut shown: Vec<&Place> = vec![];
    for place in places.iter().filter(|p| !current(p)) {
        let Some(w) = app.trees.iter().find(|w| w.tree.root == place.root) else {
            continue;
        };
        let label = match &place.page {
            Some(Page::Terminal(id)) if w.session(*id).is_none() => continue,
            Some(page) => w.title_of(page),
            None => "Overview".into(),
        };
        if shown.len() < RECENT {
            shown.push(place);
            let goal = Goal::Place(place.clone());
            add(Group::Recent, label, worktree(app, w), goal, 0);
        }
    }
    for w in &app.trees {
        for s in &w.sessions {
            let group = if waits(s) {
                Group::Waiting
            } else {
                Group::Sessions
            };
            let mut bonus = recency(&|p| p.page == Some(Page::Terminal(s.id)));
            if waits(s) {
                bonus += 40;
            }
            let mut detail = worktree(app, w);
            if s.title != s.name && !s.title.is_empty() {
                detail = format!("{} · {detail}", s.name);
            }
            let label = if s.title.is_empty() {
                &s.name
            } else {
                &s.title
            };
            add(group, clean(label), detail, Goal::Session(s.id), bonus);
        }
    }
    for w in &app.trees {
        let root = &w.tree.root;
        for t in &w.tabs {
            // Sessions have rows of their own.
            if matches!(t.page, Page::Terminal(_)) {
                continue;
            }
            let goal = Goal::Place(Place {
                root: root.clone(),
                page: Some(t.page.clone()),
            });
            let detail = format!("{} · {}", t.page.heading(w), worktree(app, w));
            add(
                Group::Tabs,
                w.title_of(&t.page),
                detail,
                goal,
                tab(root, &t.page),
            );
        }
    }
    for w in &app.trees {
        let root = &w.tree.root;
        let bonus = recency(&|p| p.root == *root);
        let detail = clean(&root.to_string_lossy());
        let goal = Goal::Worktree(root.clone());
        add(Group::Worktrees, worktree(app, w), detail, goal, bonus);
    }
    let mut project = None;
    for w in &app.trees {
        if project.replace(&w.tree.project) == Some(&w.tree.project) {
            continue;
        }
        // Return to the worktree of the project that was used last.
        let of = |p: &&Place| {
            let mut trees = app.trees.iter();
            trees.any(|other| other.tree.root == p.root && other.tree.project == w.tree.project)
        };
        let last = places.iter().find(of).map_or(&w.tree.root, |p| &p.root);
        let bonus = recency(&|p| p.root == *last);
        let detail = clean(&w.tree.project.to_string_lossy());
        let goal = Goal::Worktree(last.clone());
        add(
            Group::Projects,
            ui::label(&w.tree.project),
            detail,
            goal,
            bonus,
        );
    }
    for w in &app.trees {
        forge(app, w, &mut |label, detail, goal, page| {
            let bonus = page.map_or(0, |page| tab(&w.tree.root, &page));
            add(Group::Forge, label, detail, goal, bonus);
        });
    }
    for w in &app.trees {
        let root = &w.tree.root;
        for path in &w.recent {
            let page = Page::File(path.clone());
            if w.tabs.iter().any(|t| t.page == page) {
                continue;
            }
            let detail = format!("{} · {}", page.heading(w), worktree(app, w));
            let goal = Goal::File(root.clone(), path.clone());
            add(Group::Files, page.title(w), detail, goal, tab(root, &page));
        }
    }
    for &command in commands::ALL {
        let offered = !command.name.is_empty()
            // The palette itself, and steps that make sense only as keys.
            && ![OPEN.name, command::view::DOWN.name, command::view::UP.name]
                .contains(&command.name)
            && (command.available)(app)
            && (command.action)(app).is_some();
        if offered {
            let used = app.jump.commands.iter().position(|n| *n == command.name);
            let bonus = used.map_or(0, |at| 24 - at.min(12) as i64 * 2);
            let name = command.name.to_owned();
            add(
                Group::Commands,
                name,
                command.key(),
                Goal::Command(command),
                bonus,
            );
        }
    }
    if app.trees.get(app.selected).is_some() {
        let key = command::files::OPEN.key();
        add(
            Group::More,
            "Open a file by name".into(),
            key,
            Goal::Files,
            0,
        );
    }
    entries
}

/// What the window knows about the issues and pull requests of a worktree.
fn forge(app: &App, w: &crate::Worktree, add: &mut dyn FnMut(String, String, Goal, Option<Page>)) {
    let (root, project) = (&w.tree.root, &w.tree.project);
    let pulls = &app.forge.pulls;
    let change = pulls.change(project, root);
    if let Some(change) = change {
        let label = format!("#{} {}", change.number, clean(&change.title));
        let goal = Goal::Place(Place {
            root: root.clone(),
            page: Some(Page::Pull),
        });
        let detail = format!("Pull request · {}", worktree(app, w));
        add(label, detail, goal, Some(Page::Pull));
    }
    let repo = pulls.projects.get(project).and_then(|p| p.repo.as_ref());
    for link in pulls.links.get(root).into_iter().flatten() {
        if change.is_some_and(|c| c.url == link.url) {
            continue;
        }
        let own = repo.is_some() && link.repo.as_ref() == repo;
        let kind = match link.what {
            What::Issue => "Issue",
            What::Pull => "Pull request",
            What::Number => "Issue or pull request",
            What::Page => "Link",
        };
        let detail = format!("{kind} · {}", worktree(app, w));
        let Some(number) = link.number else {
            add(clean(&link.url), detail, Goal::Web(link.url.clone()), None);
            continue;
        };
        let details = &app.forge.issues.details;
        let known = details.get(&(project.clone(), number));
        let title = known
            .and_then(|d| d.issue.as_ref())
            .map(|i| clean(&i.title));
        let label = format!("#{number} {}", title.unwrap_or_default());
        if own && link.what == What::Issue {
            let page = Page::Issue(number);
            let goal = Goal::Place(Place {
                root: root.clone(),
                page: Some(page.clone()),
            });
            add(label.trim_end().into(), detail, goal, Some(page));
        } else {
            add(
                label.trim_end().into(),
                detail,
                Goal::Web(link.url.clone()),
                None,
            );
        }
    }
}

pub const OPEN: Command = Command {
    id: "jump.open",
    name: "Jump to…",
    place: crate::keys::Place::Window,
    bindings: &[crate::keys::Binding::new(Key::F(12)).once()],
    help: HelpRow::Row(&["jump.open"], "Jump to a place, session, tab or command"),
    action: |app| (!app.trees.is_empty()).then_some(Action::Jump(JumpAction::Open)),
    available: |app| !app.trees.is_empty(),
};

pub const BACK: Command = Command {
    id: "jump.back",
    name: "Back to the previous place",
    place: crate::keys::Place::Window,
    bindings: &[crate::keys::alt_key(Key::Left, KeyModifiers::ALT)],
    help: HelpRow::Row(
        &["jump.back", "jump.forward"],
        "Back / forward among the places you were at",
    ),
    action: |app| {
        app.can_step(-1)
            .then_some(Action::Jump(JumpAction::Step(-1)))
    },
    available: |app| app.can_step(-1),
};
pub const FORWARD: Command = Command {
    id: "jump.forward",
    name: "Forward to the next place",
    place: crate::keys::Place::Window,
    bindings: &[crate::keys::alt_key(Key::Right, KeyModifiers::ALT)],
    help: HelpRow::Shared,
    action: |app| app.can_step(1).then_some(Action::Jump(JumpAction::Step(1))),
    available: |app| app.can_step(1),
};

impl Dialog {
    pub fn open(app: &App) -> Self {
        let mut dialog = Self {
            entries: entries(app),
            query: TextField::default(),
            rows: vec![],
            list: List::default(),
        };
        dialog.search();
        dialog
    }

    fn search(&mut self) {
        let query = Query::new(&self.query);
        let mut groups: Vec<(Group, i64, Vec<Scored>)> = vec![];
        for (i, e) in self.entries.iter().enumerate() {
            // The places at the top are among the other rows, too.
            let score = match e.group {
                Group::Recent if !query.is_empty() => continue,
                Group::More => 0,
                _ if query.is_empty() => 0,
                _ => match query.score(&format!("{} {}", e.label, e.detail), None) {
                    Some(score) => {
                        // Words of the name say more than those of its place.
                        let named = query.score(&e.label, None).is_some();
                        score + e.bonus + if named { 20 } else { 0 }
                    }
                    None => continue,
                },
            };
            // Without a query each group is in the order it was used.
            let score = if query.is_empty() { e.bonus } else { score };
            match groups.iter_mut().find(|(group, ..)| *group == e.group) {
                Some((_, best, rows)) => {
                    *best = (*best).max(score);
                    rows.push((score, i));
                }
                None => groups.push((e.group, score, vec![(score, i)])),
            }
        }
        if !query.is_empty() {
            // Stable, so equal groups keep their usual order.
            groups.sort_by_key(|(group, best, _)| (*group == Group::More, -best));
        }
        self.rows.clear();
        for (group, _, mut rows) in groups {
            rows.sort_by_key(|(score, _)| -score);
            self.rows.push(Row::Heading(group));
            self.rows
                .extend(rows.into_iter().map(|(_, i)| Row::Entry(i)));
        }
        self.list.reset(1);
    }

    /// Leave out headings while moving.
    fn settle(&mut self, down: bool) {
        if matches!(self.rows.get(self.list.index), Some(Row::Heading(_))) {
            // The first row is a heading, and none is the last.
            let down = down || self.list.index == 0;
            self.list.step(if down { 1 } else { -1 }, self.rows.len());
        }
    }

    fn choose(&self) -> Flow {
        let Some(Row::Entry(i)) = self.rows.get(self.list.index) else {
            return Flow::Stay;
        };
        let (goal, query) = (self.entries[*i].goal.clone(), self.query.to_string());
        Flow::then(move |app| app.jump_to(goal, &query))
    }

    fn key(&mut self, key: &KeyEvent) -> Flow {
        match key.code {
            Key::Esc => return Flow::Close,
            _ if OPEN.shortcut().pressed(key) => return Flow::Close,
            Key::Enter => return self.choose(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                self.list.key(key, self.rows.len(), 8);
                self.settle(matches!(key.code, Key::Down | Key::PageDown));
            }
            _ if key.modifiers.contains(KeyModifiers::ALT) => {}
            _ => {
                let old = self.query.clone();
                if self.query.key(key) == Ok(Edit::Changed) {
                    if self.query.len() > QUERY {
                        self.query = old;
                    } else {
                        self.search();
                    }
                }
            }
        }
        Flow::Stay
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        layout.targets.clear();
        let p = theme::get();
        let a = f.area();
        let (width, height) = (a.width.min(96), a.height.min(28));
        let dialog = Rect::new(a.x + (a.width - width) / 2, a.y, width, height);
        f.render_widget(ClearOverlay, dialog);
        let block = Block::bordered()
            .title(" Jump to ")
            .border_style(Style::new().fg(p.mint));
        f.render_widget(block.bg(p.side), dialog);
        let r = inset(dialog, 2, 1);
        row(f, r, 0, "⌕".fg(p.mint));
        let field = cut(strip(r, 0), 2, r.width);
        if self.query.is_empty() {
            let hint = cut(field, 1, field.width);
            row(
                f,
                hint,
                0,
                "Project, session, tab, file or command".fg(p.muted),
            );
        }
        self.query.draw(f, field, true, p.text);

        let list = Rect::new(r.x, r.y + 1, r.width, r.height - 2);
        let query = Query::new(&self.query);
        let mut first = self.list.first(self.rows.len(), list.height.into());
        // Show the heading above the first row again on the way up.
        if first == 1 && self.list.index == 1 {
            first = 0;
        }
        for (i, line) in (first..self.rows.len()).zip(list.rows()) {
            let entry = match &self.rows[i] {
                Row::Heading(group) => {
                    row(f, line, 0, group.name().fg(p.muted).bold());
                    continue;
                }
                Row::Entry(entry) => &self.entries[*entry],
            };
            let selected = i == self.list.index;
            if selected {
                ui::paint(f, line, p.selected);
            }
            let ink = match entry.group {
                Group::Waiting => p.gold,
                _ if selected => p.mint,
                _ => p.text,
            };
            let room = usize::from(line.width.saturating_sub(2));
            // The name goes first, and its place takes what is left.
            let label = tree::fit(&entry.label, room as u16);
            let mut spans = vec![(if selected { "› " } else { "  " }).fg(p.mint)];
            let left = room.saturating_sub(label.width() + 2);
            spans.extend(highlight(
                &label,
                &query,
                room,
                Style::new().fg(ink),
                Style::new().fg(p.gold).bold(),
            ));
            f.render_widget(Line::from(spans), line);
            if left >= 4 {
                let detail = tree::fit(&entry.detail, left as u16);
                f.render_widget(Line::from(detail.fg(p.muted)).right_aligned(), line);
            }
            layout.add(line, Action::Jump(JumpAction::Row(i)));
        }

        let bar = strip(r, r.height - 1);
        let keys = if app.show_keys() && bar.width > 40 {
            "↑ ↓  Enter  Esc"
        } else {
            ""
        };
        row(f, bar, 0, keys.fg(p.muted));
        let close = cut(bar, bar.width - 7, 7);
        layout.button(f, close, "Close", false, Action::Jump(JumpAction::Close));
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        match event {
            Event::Key(key) => return Ok(self.key(&key)),
            Event::Paste(text) => {
                self.query.insert_clipped(&text, QUERY);
                self.search();
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.list.scroll(-3),
                MouseEventKind::ScrollDown => self.list.scroll(3),
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Jump(JumpAction::Row(i))) if i < self.rows.len() => {
                            self.list.select(i);
                            return Ok(self.choose());
                        }
                        Some(Action::Jump(JumpAction::Close)) => return Ok(Flow::Close),
                        _ => {}
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
