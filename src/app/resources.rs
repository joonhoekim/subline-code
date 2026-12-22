//! The resources page: what it lists, what is selected and ending things from
//! there. Measuring is in `crate::resources`.
use super::*;

use crate::{
    background::{Job, Pace},
    ports::Process,
    resources::{
        Group, Meter, Owner, Program, Sample,
        alert::{Alerts, Kinds},
        disk::{self, Walk},
        end, size,
    },
    sync::panes,
    widgets::{Confirm, List},
};
use overlay::Flow;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Memory,
    Cpu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResourceAction {
    Show,
    /// Select a row by its place in the list, or unfold the selected one.
    Row(usize),
    Step(i32),
    /// Show or hide what a row is made of.
    Enter,
    Sort(Sort),
    End,
    Measure,
    Stop,
    Remove,
    Dismiss(Kinds),
}

pub const SHOW: Command = Command {
    id: "resources.show",
    name: "Resources",
    place: Place::Window,
    bindings: &[char('M')],
    help: HelpRow::Row(&["resources.show"], "Processor, memory and disk use"),
    action: |app| (!app.trees.is_empty()).then_some(Action::Resources(ResourceAction::Show)),
    available: |app| !app.trees.is_empty(),
};
pub const END: Command = Command {
    id: "resources.end",
    name: "End…",
    place: Place::Resources,
    bindings: &[char('K'), Binding::new(Key::Delete)],
    help: HelpRow::Row(
        &["resources.end", "resources.measure"],
        "End a program / measure the disk in Resources",
    ),
    action: |app| in_page(app).then_some(Action::Resources(ResourceAction::End)),
    available: in_page,
};
pub const MEASURE: Command = Command {
    id: "resources.measure",
    name: "Measure disk",
    place: Place::Resources,
    bindings: &[char('d')],
    help: HelpRow::Shared,
    action: |app| in_page(app).then_some(Action::Resources(ResourceAction::Measure)),
    available: in_page,
};

fn in_page(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    !app.focus_right && tree.is_some_and(|w| w.page() == Some(&Page::Resources))
}

/// What a row is about. It outlives a new sample.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Session(u64),
    /// All sessions of workers. They get one row, however many there are.
    Workers,
    Daemon,
    Window,
    Program(Process),
    Worktree(PathBuf),
    /// A build folder of a worktree. It cannot be selected.
    Built(PathBuf),
}

pub struct Row {
    pub item: Item,
    pub name: String,
    pub detail: String,
    pub cpu: Option<f32>,
    pub bytes: Option<u64>,
    /// Whether its rows show, when it has any.
    pub open: Option<bool>,
    pub inner: bool,
}

type Outcome = Result<String, String>;

#[derive(Default)]
pub struct Resources {
    pub alerts: Alerts,
    pub sample: Option<Result<Sample, String>>,
    meter: Arc<Mutex<Meter>>,
    pub sort: Sort,
    open: HashSet<Item>,
    selected: Option<Item>,
    pub list: List,
    pub trees: Vec<disk::Tree>,
    pub walk: Option<Walk>,
    /// How many worktrees the walk is through with.
    pub walked: usize,
    ending: Option<(Item, Receiver<Outcome>)>,
    /// Asked to end and still there, so the next try uses force.
    stubborn: HashSet<Process>,
    pub message: Option<Outcome>,
}

fn unread(group: &Group) -> &'static str {
    match group.programs.is_empty() {
        true => "cannot be read",
        false => "",
    }
}

impl Resources {
    pub fn ending(&self) -> bool {
        self.ending.is_some()
    }

    fn groups(&self) -> &[Group] {
        match &self.sample {
            Some(Ok(sample)) => &sample.groups,
            _ => &[],
        }
    }

    fn programs<'a>(&self, rows: &mut Vec<Row>, programs: impl Iterator<Item = &'a Program>) {
        let mut programs: Vec<_> = programs.collect();
        programs.sort_by(|a, b| order(self.sort, (a.cpu, a.memory), (b.cpu, b.memory)));
        rows.extend(programs.into_iter().map(|p| Row {
            item: Item::Program(p.process),
            name: clean(&p.name),
            detail: p.process.pid().to_string(),
            cpu: p.cpu,
            bytes: p.memory,
            open: None,
            inner: true,
        }));
    }

    /// The processes, the heaviest first. Workers share a row.
    pub fn processes(&self) -> Vec<Row> {
        let mut heads: Vec<(Row, Vec<&Program>)> = vec![];
        let mut workers = Vec::new();
        let mut count = 0;
        for group in self.groups() {
            let (item, name, detail) = match &group.owner {
                Owner::Session { worker: true, .. } => {
                    workers.extend(&group.programs);
                    count += 1;
                    continue;
                }
                Owner::Session {
                    id, name, agent, ..
                } => {
                    let agent = agent.as_deref().unwrap_or(unread(group));
                    (Item::Session(*id), name.clone(), clean(agent))
                }
                Owner::Daemon => (Item::Daemon, "Session daemon".into(), String::new()),
                Owner::Window => (Item::Window, "This window".into(), "slc".into()),
            };
            let row = Row {
                open: (group.programs.len() > 1).then(|| self.open.contains(&item)),
                item,
                name,
                detail,
                cpu: group.cpu(),
                bytes: group.memory(),
                inner: false,
            };
            heads.push((row, group.programs.iter().collect()));
        }
        if count > 0 {
            let group = Group {
                owner: Owner::Daemon,
                programs: workers.iter().map(|p| (*p).clone()).collect(),
            };
            let row = Row {
                item: Item::Workers,
                name: "Task workers".into(),
                detail: format!("{count} sessions"),
                cpu: group.cpu(),
                bytes: group.memory(),
                open: Some(self.open.contains(&Item::Workers)),
                inner: false,
            };
            heads.push((row, workers));
        }
        heads.sort_by(|(a, _), (b, _)| order(self.sort, (a.cpu, a.bytes), (b.cpu, b.bytes)));
        let mut rows = vec![];
        for (row, programs) in heads {
            let open = row.open == Some(true);
            rows.push(row);
            if open {
                self.programs(&mut rows, programs.into_iter());
            }
        }
        rows
    }

    /// The measured worktrees, the largest first, with their build folders.
    pub fn disks(&self, app: &App) -> Vec<Row> {
        let mut rows = vec![];
        for tree in &self.trees {
            let Some(w) = app.trees.iter().find(|w| w.tree.root == tree.root) else {
                continue;
            };
            let item = Item::Worktree(tree.root.clone());
            let open = self.open.contains(&item);
            let mut detail = match tree.rebuildable() {
                0 => String::new(),
                built => format!("{} built", size(built)),
            };
            if tree.unread > 0 {
                detail += &format!(" · {} folders unread", tree.unread);
            }
            let name = tree.root.file_name().unwrap_or_default().to_string_lossy();
            rows.push(Row {
                item,
                name: match w.tree.git {
                    true => format!("{} · {}", clean(&name), clean(&w.tree.branch)),
                    false => clean(&name),
                },
                detail,
                cpu: None,
                bytes: Some(tree.total),
                open: (!tree.built.is_empty()).then_some(open),
                inner: false,
            });
            if open {
                rows.extend(tree.built.iter().take(MOST_BUILT).map(|(path, bytes)| Row {
                    item: Item::Built(tree.root.join(path)),
                    name: clean(&path.to_string_lossy()),
                    detail: String::new(),
                    cpu: None,
                    bytes: Some(*bytes),
                    open: None,
                    inner: true,
                }));
            }
        }
        rows
    }
}

/// The largest say enough. A project can have a folder for each package.
const MOST_BUILT: usize = 20;

type Weight = (Option<f32>, Option<u64>);

fn order(sort: Sort, a: Weight, b: Weight) -> std::cmp::Ordering {
    let cpu = |w: Weight| w.0.unwrap_or(-1.0);
    let by_cpu = || cpu(b).total_cmp(&cpu(a));
    let by_memory = || b.1.cmp(&a.1);
    match sort {
        Sort::Memory => by_memory().then_with(by_cpu),
        Sort::Cpu => by_cpu().then_with(by_memory),
    }
}

/// Reads what runs while the page is on screen.
pub struct SampleJob(Arc<Mutex<Meter>>);

impl Job for SampleJob {
    type Reply = Result<Sample, String>;
    const PACE: Pace = Pace::fixed(Duration::from_secs(2));

    fn visible(app: &App) -> Option<Self> {
        app.trees.get(app.selected)?;
        let shown = panes(app).any(|(_, page)| *page == Page::Resources);
        shown.then(|| Self(app.resources.meter.clone()))
    }

    fn urgent(app: &App) -> bool {
        app.resources.sample.is_none()
    }

    fn read(self) -> Self::Reply {
        let mut meter = self.0.lock().unwrap_or_else(|e| e.into_inner());
        meter.sample(true).map_err(|e| clean(&e.to_string()))
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        app.resources.sample = Some(reply);
        app.settle_resources();
        true
    }
}

/// Whether this program is below `process`, as in a shell in a shell.
fn carries_window(process: Process) -> bool {
    let own = Process::read(std::process::id());
    std::iter::successors(own, |p| p.parent().and_then(Process::read))
        .any(|p| p.pid() == process.pid())
}

impl ResourceAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        app.resources.message = None;
        match self {
            Self::Show => {
                app.remember();
                app.focus_right = false;
                app.current_mut().open(Page::Resources);
                app.load()?;
            }
            Self::Row(i) => {
                let rows = app.resource_rows();
                let Some(row) = rows.get(i) else {
                    return Ok(());
                };
                if app.resources.selected.as_ref() == Some(&row.item) {
                    return app.enter_resource();
                }
                app.resources.list.select(i);
                app.resources.selected = Some(row.item.clone());
            }
            Self::Step(delta) => {
                let rows = app.resource_rows();
                let list = &mut app.resources.list;
                let before = list.index;
                list.step(delta as isize, rows.len());
                // A build folder is no target. Go past them, or stay.
                let ahead: Vec<usize> = match delta > 0 {
                    true => (list.index..rows.len()).collect(),
                    false => (0..=list.index).rev().collect(),
                };
                let target = |i: &&usize| !matches!(rows[**i].item, Item::Built(_));
                let index = ahead.iter().find(target).copied().unwrap_or(before);
                list.select(index);
                app.resources.selected = rows.get(index).map(|r| r.item.clone());
            }
            Self::Enter => app.enter_resource()?,
            Self::Sort(sort) => {
                app.resources.sort = sort;
                app.settle_resources();
            }
            Self::End => app.ask_to_end()?,
            Self::Measure => {
                let resources = &mut app.resources;
                resources.trees.clear();
                resources.walked = 0;
                resources.walk = Some(Walk::start(app.roots.clone()));
            }
            Self::Stop => app.resources.walk = None,
            Self::Remove => {
                let Some(Item::Worktree(root)) = &app.resources.selected else {
                    return Err("Choose a worktree".into());
                };
                let index = app.roots.iter().position(|r| r == root);
                let index = index.ok_or("The worktree is gone")?;
                WorktreeAction::Remove(index).run(app)?;
            }
            Self::Dismiss(kind) => app.resources.alerts.dismiss(kind),
        }
        Ok(())
    }
}

impl App {
    /// The rows of the page from top to bottom.
    pub fn resource_rows(&self) -> Vec<Row> {
        let mut rows = self.resources.processes();
        rows.extend(self.resources.disks(self));
        rows
    }

    /// The selected worktree of the page, if it can be removed.
    pub fn resource_worktree(&self) -> bool {
        let Some(Item::Worktree(root)) = &self.resources.selected else {
            return false;
        };
        let mut trees = self.trees.iter().map(|w| &w.tree);
        trees.any(|t| t.root == *root && worktrees::linked(t))
    }

    /// Keep the selection on its item when rows come, go or change places.
    fn settle_resources(&mut self) {
        let rows = self.resource_rows();
        let at = |item: &Item| rows.iter().position(|r| r.item == *item);
        let resources = &mut self.resources;
        match resources.selected.as_ref().and_then(at) {
            Some(i) => resources.list.index = i,
            None => {
                let i = resources.list.index.min(rows.len().saturating_sub(1));
                resources.list.index = i;
                resources.selected = rows.get(i).map(|r| r.item.clone());
            }
        }
        if let Some(Ok(sample)) = &resources.sample {
            let programs = sample.groups.iter().flat_map(|g| &g.programs);
            let live: HashSet<_> = programs.map(|p| p.process).collect();
            resources.stubborn.retain(|p| live.contains(p));
            resources.open.retain(|item| match item {
                Item::Session(id) => rows.iter().any(|r| r.item == Item::Session(*id)),
                _ => true,
            });
        }
    }

    fn enter_resource(&mut self) -> Result<(), String> {
        let rows = self.resource_rows();
        let Some(row) = rows.get(self.resources.list.index) else {
            return Ok(());
        };
        if row.open.is_some() && !self.resources.open.remove(&row.item) {
            self.resources.open.insert(row.item.clone());
        }
        self.settle_resources();
        Ok(())
    }

    fn ask_to_end(&mut self) -> Result<(), String> {
        if self.resources.ending() {
            return Err("Something is still ending".into());
        }
        let item = self.resources.selected.clone();
        let nothing = || "Choose a session or a program to end".to_owned();
        let item = item.ok_or_else(nothing)?;
        let has = |g: &&Group| match &item {
            Item::Session(id) => {
                matches!(&g.owner, Owner::Session { id: i, worker: false, .. } if i == id)
            }
            Item::Program(p) => g.programs.iter().any(|q| q.process == *p),
            Item::Daemon => g.owner == Owner::Daemon,
            Item::Window => g.owner == Owner::Window,
            _ => false,
        };
        const WORKER: &str = "End a worker with slc task stop, so that its lead learns of it";
        if item == Item::Workers {
            return Err(WORKER.into());
        }
        let group = self.resources.groups().iter().find(has);
        let group = group.ok_or_else(nothing)?.clone();
        let line = |p: &Program| {
            let memory = p.memory.map(size).unwrap_or_default();
            format!("{} ({})  {memory}", clean(&p.name), p.process.pid())
        };
        let (id, name, own, worker) = match &group.owner {
            Owner::Daemon => return Err("The daemon holds every session".into()),
            Owner::Window => return Err("This is the window itself. Quit it with q".into()),
            Owner::Session {
                id,
                name,
                own,
                worker,
                ..
            } => (*id, name.clone(), *own, *worker),
        };
        let first = group.programs.first().map(|p| p.process);
        let first = first.ok_or("The programs of this session cannot be read")?;
        let program = match item {
            Item::Program(p) if p != first => group.programs.iter().find(|q| q.process == p),
            _ => None,
        };
        if let Some(program) = program {
            let (process, label) = (program.process, clean(&program.name));
            if carries_window(process) {
                return Err(format!("This window runs in {label}. Quit it with q"));
            }
            let force = self.resources.stubborn.contains(&process);
            let title = match force {
                true => format!("End {label} ({}) by force?", process.pid()),
                false => format!("End {label} ({})?", process.pid()),
            };
            self.overlay.open(Confirm {
                title,
                note: match force {
                    true => "It did not end when asked. What it did not save is lost.".into(),
                    false => "It is asked to end. What it does not save is lost.".into(),
                },
                items: vec![line(program), format!("in session {name}")],
                button: "End",
                run: Box::new(move |app| {
                    let label = label.clone();
                    app.end(Item::Program(process), move || {
                        end::process(process, &label, force)
                    });
                    Ok(Flow::Close)
                }),
            });
            return Ok(());
        }
        // The first program of a session is the session.
        if worker {
            return Err(WORKER.into());
        }
        if own {
            return Err("This window runs in that session. Quit it with q".into());
        }
        self.overlay.open(Confirm {
            title: format!("End session {name}?"),
            note: "Its programs stop. What they did not save is lost.".into(),
            items: group.programs.iter().map(line).collect(),
            button: "End",
            run: Box::new(move |app| {
                let name = name.clone();
                app.end(Item::Session(id), move || end::session(id, &name, first));
                Ok(Flow::Close)
            }),
        });
        Ok(())
    }

    fn end(&mut self, item: Item, how: impl FnOnce() -> Outcome + Send + 'static) {
        let (send, result) = mpsc::channel();
        std::thread::spawn(move || send.send(how()));
        self.resources.ending = Some((item, result));
    }

    /// Collect what threads of the page have done.
    pub fn poll_resources(&mut self) -> bool {
        let mut changed = false;
        if let Some((item, result)) = &self.resources.ending {
            let outcome = match result.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Ending stopped".into())),
            };
            if let Some(mut outcome) = outcome {
                if let (Item::Program(p), Err(text)) = (item, &mut outcome)
                    && p.alive()
                {
                    self.resources.stubborn.insert(*p);
                    text.push_str(". End it again to use force");
                }
                self.resources.message = Some(outcome);
                self.resources.ending = None;
                changed = true;
            }
        }
        if let Some(walk) = &self.resources.walk {
            let (trees, walked) = walk.take();
            changed |= walked != self.resources.walked;
            self.resources.walked = walked;
            self.resources.trees.extend(trees);
            let by_size =
                |a: &disk::Tree, b: &disk::Tree| (b.total, &a.root).cmp(&(a.total, &b.root));
            self.resources.trees.sort_by(by_size);
            if walked == walk.count {
                self.resources.walk = None;
                changed = true;
            }
            if changed {
                self.settle_resources();
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests;
