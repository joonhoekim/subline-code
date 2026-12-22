//! Worktree creation is shared by the interactive form and the headless
//! command: prepare, answer what needs an answer, then create. Nothing exists
//! before the last step.
use crate::{
    Action, App,
    agents::{
        catalog::{self, Agent},
        options,
    },
    create, forge, held,
    include::{self, Progress},
    overlay::{Flow, Overlay},
    project_settings::{Script, Settings, Stores},
    projects::Tree,
    sessions::clean,
    setup::{self, After},
    ui::{self, Layout},
    widgets::{Ask, Edit, Refused, TextField},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::Frame;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed, mpsc},
    thread,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Branch,
    Base,
    Path,
    Agent,
    Prompt,
}

/// What starts in the new worktree.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Program {
    #[default]
    None,
    Agent {
        name: String,
        prompt: String,
    },
    Command(Vec<String>),
}

#[derive(Clone)]
pub struct Request {
    pub stores: Stores,
    pub source: Tree,
    pub branch: TextField,
    pub base: TextField,
    pub existing: bool,
    pub path: TextField,
    /// The issue or pull request it is for.
    pub origin: Option<forge::start::Origin>,
    pub program: Program,
    /// A worktree of this branch that is already there. Only the program
    /// starts in it.
    pub open: Option<PathBuf>,
    /// Keep a shell after the setup command, for a person who watches it.
    pub keep_shell: bool,
    /// The agent asks permission, also where the user has it never ask.
    pub asks: bool,
    /// Leave the setup command to the caller, in `Created::held_setup`.
    pub hold_setup: bool,
}

impl Request {
    pub fn new(source: Tree, stores: Stores) -> Self {
        Self {
            stores,
            source,
            branch: Default::default(),
            base: Default::default(),
            existing: false,
            path: Default::default(),
            origin: None,
            program: Program::None,
            open: None,
            keep_shell: false,
            asks: false,
            hold_setup: false,
        }
    }

    pub fn target(&self, settings: &Settings) -> PathBuf {
        if !self.path.is_empty() {
            return self.source.root.join(&*self.path);
        }
        settings.folder(&self.branch)
    }

    /// The commits are from somebody the project gives no access. The user
    /// approved the setup command for the project's own files, and most of
    /// them run what the checkout says. Ignored files can hold secrets.
    fn foreign(&self) -> bool {
        self.origin.as_ref().is_some_and(|origin| origin.foreign)
    }

    /// Read the project's settings and look at what a creation involves.
    pub fn prepare(self) -> Result<Prepared, String> {
        let mut settings = self.stores.load(&self.source.project);
        let mut vars = vec![];
        let command = match &self.program {
            Program::None => vec![],
            Program::Agent { name, prompt } => {
                let launch = match self.asks {
                    true => options::launch_asking(name, prompt, &settings)?,
                    false => options::launch(name, prompt, &settings)?,
                };
                vars = launch.vars;
                launch.command
            }
            Program::Command(words) => words.clone(),
        };
        settings.add_variables(vars.clone());
        let mut copy = include::Plan::default();
        if self.open.is_none() {
            // A bare repository has no checkout of its own to copy from.
            let main = &self.source.project;
            let from = if main.join(".git").exists() {
                main
            } else {
                &self.source.root
            };
            copy = include::plan(from, settings.copy())?;
        }
        let mut held = include::Plan::default();
        if self.foreign() {
            std::mem::swap(&mut copy, &mut held);
        }
        Ok(Prepared {
            request: self,
            settings,
            command,
            vars,
            copy,
            held,
            answers: BTreeMap::new(),
            copies: None,
        })
    }
}

/// A creation that is ready to go once its questions are answered.
pub struct Prepared {
    request: Request,
    settings: Settings,
    command: Vec<String>,
    /// Those of the agent, which outlive a new reading of the settings.
    vars: Vec<Vec<u8>>,
    copy: include::Plan,
    /// Files that stay out of a fork's code until the user has them copied.
    held: include::Plan,
    /// The texts the user approved, or None for one to leave out.
    answers: BTreeMap<&'static str, Option<String>>,
    copies: Option<bool>,
}

#[derive(Debug, Default)]
pub struct Created {
    pub path: PathBuf,
    /// The program, or the setup command when there is no program.
    pub session: Option<u64>,
    /// The setup command where it runs beside the program.
    pub setup: Option<u64>,
    pub notes: Vec<String>,
    /// The worktree is there, but something after it did not work.
    pub failure: Option<String>,
    /// The setup command that the caller runs.
    pub held_setup: Option<String>,
}

impl Prepared {
    pub fn problems(&self) -> impl Iterator<Item = String> {
        self.settings.problems.iter().map(ToString::to_string)
    }

    /// What the repository wants to run or set and the user has not seen yet,
    /// as key and exact text.
    pub fn approval(&self) -> Option<(&'static str, String)> {
        let keys = if self.request.open.is_some() || self.request.foreign() {
            &["env"][..]
        } else {
            &["setup", "env"]
        };
        keys.iter()
            .filter(|key| !self.answers.contains_key(*key))
            .find_map(|key| Some((*key, self.settings.unapproved(key)?)))
    }

    /// None leaves it out this time.
    pub fn answer(&mut self, key: &'static str, approved: Option<String>) {
        self.answers.insert(key, approved);
    }

    pub fn copy_question(&self) -> Option<String> {
        if self.copies.is_some() {
            return None;
        }
        self.copy.question(self.settings.copy_limit())
    }

    pub fn answer_copy(&mut self, copy: bool) {
        self.copies = Some(copy);
    }

    pub fn copy_plan(&self) -> &include::Plan {
        &self.copy
    }

    pub fn run(mut self, progress: &Arc<Progress>) -> Result<Created, String> {
        let project = self.request.source.project.clone();
        for (key, text) in &self.answers {
            if let Some(text) = text {
                self.request.stores.approve(&project, key, text)?;
            }
        }
        if self.answers.values().any(Option::is_some) {
            self.settings = self.request.stores.load(&project);
            self.settings.add_variables(self.vars.clone());
            for (key, text) in &self.answers {
                if text.is_some() && self.settings.unapproved(key).is_some() {
                    return Err(format!("The {key} setting changed. Try again"));
                }
            }
        }
        if let Some(path) = &self.request.open {
            let mut created = Created {
                path: path.clone(),
                ..Created::default()
            };
            let result = setup::program_in(path, &self.settings, self.command);
            created.started(result);
            return Ok(created);
        }
        let request = &self.request;
        let base = match (request.existing, &*request.base) {
            (true, _) => None,
            (_, "") => Some(self.settings.base().unwrap_or("HEAD")),
            (_, base) => Some(base),
        };
        let target = request.target(&self.settings);
        let (path, notes) = match &request.origin {
            Some(origin) => origin.create(request, base, &target)?,
            None => {
                let root = &request.source.root;
                let path = create::create(root, &request.branch, base, &target)?;
                (path, vec![])
            }
        };
        let mut created = Created {
            path: path.clone(),
            notes,
            ..Created::default()
        };
        let mut left = vec![];
        if !self.held.is_empty() {
            left.push(format!("{} not copied", self.held.summary()));
            if let Err(e) = held::mark(&path, &self.held) {
                created
                    .notes
                    .push(format!("They will not be offered later · {e}"));
            }
        }
        if self.copies == Some(false) {
            created.notes.push("Files not copied".into());
        } else {
            match include::copy(&self.copy, &path, progress) {
                Ok(notes) => created.notes.extend(include::notes(notes)),
                Err(e) => created.failure = Some(e),
            }
        }
        let tree = Tree {
            root: path,
            branch: request.branch.to_string(),
            ..request.source.clone()
        };
        let text = match self.settings.script("setup") {
            Script::Ready(_) | Script::Unapproved(_) if request.foreign() => {
                left.push("Setup command not run".into());
                String::new()
            }
            Script::Ready(text) if self.answers.get("setup") != Some(&None) => text,
            Script::None => String::new(),
            _ => {
                created.notes.push("Setup command not run".into());
                String::new()
            }
        };
        if !left.is_empty() {
            created.notes.push(format!(
                "{}, because the commits come from a fork. Look at them, then \
                 use Run setup or slc worktree setup",
                left.join(". ")
            ));
        }
        // Without its files a setup would only fail in a more confusing way.
        if created.failure.is_some() {
            if !text.is_empty() || !self.command.is_empty() {
                created.notes.push("Nothing started".into());
            }
            return Ok(created);
        }
        if self.settings.unapproved("env").is_some() {
            created
                .notes
                .push("The repository's variables are not set".into());
        }
        let waits = self.settings.waits() && !self.command.is_empty();
        if request.hold_setup {
            created.held_setup = Some(text).filter(|t| !t.is_empty());
        } else if !text.is_empty() {
            let after = if waits {
                After::Run(std::mem::take(&mut self.command))
            } else if self.command.is_empty() && request.keep_shell {
                After::Shell
            } else {
                After::Close
            };
            let result = setup::start(&tree, &self.settings, &text, &after);
            created.started(result);
            if created.failure.is_some() {
                return Ok(created);
            }
        }
        if !self.command.is_empty() {
            created.setup = created.session.take();
            let result = setup::program_in(&tree.root, &self.settings, self.command);
            created.started(result);
        }
        Ok(created)
    }
}

impl Created {
    fn started(&mut self, result: Result<u64, String>) {
        match result {
            Ok(id) => self.session = Some(id),
            Err(e) => self.failure = Some(format!("Could not start a session · {e}")),
        }
    }
}

type Reply<T> = mpsc::Receiver<Result<T, String>>;

/// What the form waits for. Threads do the work.
enum Work {
    Prepare(Reply<Prepared>),
    Create(Reply<Created>, Arc<Progress>, include::Plan),
}

fn spawn<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(run());
    });
    rx
}

pub struct Form {
    pub request: Request,
    pub field: Field,
    pub error: Option<String>,
    /// Defaults for the hints. They are read once the form is open.
    pub settings: Option<Settings>,
    pub agents: Vec<Agent>,
    /// Position in `agents`.
    pub agent: Option<usize>,
    pub prompt: TextField,
    /// A brief the user has written already, instead of `prompt`.
    pub brief: Option<String>,
    /// What is happening, while it is.
    pub status: String,
    load: Option<mpsc::Receiver<(Settings, Vec<Agent>)>>,
    work: Option<Work>,
}

impl Form {
    pub fn new(tree: Tree, stores: Stores) -> Self {
        let project = tree.project.clone();
        let request = Request::new(tree, stores.clone());
        let load = spawn(move || (stores.load(&project), catalog::catalog()));
        Self {
            request: Request {
                keep_shell: true,
                ..request
            },
            field: Field::Branch,
            error: None,
            settings: None,
            agents: vec![],
            agent: None,
            prompt: Default::default(),
            brief: None,
            status: String::new(),
            load: Some(load),
            work: None,
        }
    }
    /// Start this agent with a brief that the user has read.
    pub fn hand(&mut self, agent: Agent, brief: String) {
        self.agents = vec![agent];
        self.agent = Some(0);
        self.brief = Some(brief);
        self.request.asks = true;
    }
    pub fn busy(&self) -> bool {
        self.work.is_some()
    }
    pub fn copying(&self) -> bool {
        matches!(&self.work, Some(Work::Create(_, _, plan)) if !plan.is_empty())
    }
    pub fn submit(&mut self) {
        if self.busy() {
            return;
        }
        if self.request.branch.is_empty() {
            self.error = Some("Enter a branch name".into());
            self.focus(Field::Branch);
            return;
        }
        self.error = None;
        let mut request = self.request.clone();
        if let Some(i) = self.agent {
            request.program = Program::Agent {
                name: self.agents[i].id.clone(),
                prompt: match &self.brief {
                    Some(brief) => brief.clone(),
                    None => self.prompt.to_string(),
                },
            };
        }
        self.status = "Checking the project…".into();
        self.work = Some(Work::Prepare(spawn(move || request.prepare())));
    }
    fn create(&mut self, prepared: Prepared) {
        let progress = Arc::new(Progress::default());
        let plan = prepared.copy_plan().clone();
        let shared = progress.clone();
        self.status = if prepared.request.open.is_some() {
            "Starting…".into()
        } else {
            "Creating worktree…".into()
        };
        let reply = spawn(move || prepared.run(&shared));
        self.work = Some(Work::Create(reply, progress, plan));
    }
    /// Hand the form to a question that can bring it back.
    pub fn take(&mut self) -> Self {
        Self {
            request: self.request.clone(),
            field: self.field,
            error: None,
            settings: self.settings.take(),
            agents: std::mem::take(&mut self.agents),
            agent: self.agent,
            prompt: std::mem::take(&mut self.prompt),
            brief: self.brief.take(),
            status: String::new(),
            load: self.load.take(),
            work: None,
        }
    }
    pub fn focus(&mut self, field: Field) {
        self.field = field;
        if let Some(input) = self.input() {
            input.move_to_end();
        }
    }
    /// The fields that apply now, from the top.
    fn fields(&self) -> impl Iterator<Item = Field> {
        let existing = self.request.existing;
        let agent = self.agent.is_some() && self.brief.is_none();
        use Field::*;
        [Branch, Base, Path, Agent, Prompt]
            .into_iter()
            .filter(move |f| (*f != Base || !existing) && (*f != Prompt || agent))
    }
    pub fn step(&mut self, forward: bool) {
        let fields: Vec<_> = self.fields().collect();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        let step = if forward { 1 } else { fields.len() - 1 };
        self.focus(fields[(at + step) % fields.len()]);
    }
    fn input(&mut self) -> Option<&mut TextField> {
        match self.field {
            Field::Branch => Some(&mut self.request.branch),
            Field::Base => Some(&mut self.request.base),
            Field::Path => Some(&mut self.request.path),
            Field::Agent => None,
            Field::Prompt => Some(&mut self.prompt),
        }
    }
    fn edited(&mut self, result: Result<Edit, Refused>) {
        match result {
            Ok(Edit::Changed) => self.error = None,
            Ok(_) => {}
            Err(_) => self.error = Some("Use a single line of up to 4096 bytes".into()),
        }
    }
    /// No agent comes before the first and after the last.
    fn cycle_agent(&mut self, forward: bool) {
        let count = self.agents.len() + 1;
        let now = self.agent.map_or(0, |i| i + 1);
        let next = (now + if forward { 1 } else { count - 1 }) % count;
        self.agent = next.checked_sub(1);
        self.error = None;
        self.focus(Field::Agent);
    }
}

impl Form {
    fn choose(&mut self, app: &App, action: Action) -> Flow {
        match action {
            Action::Cancel => return Flow::Close,
            Action::Existing(existing) => {
                self.request.existing = existing;
                self.error = None;
                self.focus(Field::Branch)
            }
            Action::Input(field) => self.focus(field),
            Action::Choice(i) => self.cycle_agent(i != 0),
            Action::Submit => {
                self.request.open = None;
                let req = &self.request;
                if let Some(reference) = forge::start::reference(&req.branch) {
                    return forge::prepare(self.take(), reference);
                }
                if req.existing
                    && req.path.is_empty()
                    && let Some(w) = app.trees.iter().find(|w| {
                        w.tree.project == req.source.project && req.branch == *w.tree.branch
                    })
                {
                    if self.agent.is_none() {
                        return reveal(Created {
                            path: w.tree.root.clone(),
                            ..Created::default()
                        });
                    }
                    self.request.open = Some(w.tree.root.clone());
                }
                self.submit()
            }
            _ => (),
        }
        Flow::Stay
    }
}

fn reveal(created: Created) -> Flow {
    Flow::then(move |app| {
        app.reveal(created.path)?;
        if let Some(id) = created.session {
            app.open_started(id, created.setup);
        }
        let mut notes = created.notes;
        notes.splice(..0, created.failure);
        if !notes.is_empty() {
            app.error = Some(clean(&notes.join("  ·  ").replace('\n', " ")));
        }
        Ok(true)
    })
}

/// Ask the next open question, or go ahead without one.
fn proceed(app: &mut App, mut form: Form, mut prepared: Prepared) -> Result<bool, String> {
    if let Some((key, text)) = prepared.approval() {
        let (title, note) = match key {
            "setup" => (
                "Run this setup command?",
                "In .slc.toml. Asked again if it changes.",
            ),
            _ => (
                "Set these variables?",
                "In .slc.toml, for this project's sessions.",
            ),
        };
        let lines = text.lines().map(str::to_owned).collect();
        let choices = vec![('a', "Approve"), ('s', "Skip")];
        app.overlay
            .open(Ask::new(title, note, lines, choices, move |app, choice| {
                match choice {
                    Some(0) => prepared.answer(key, Some(text)),
                    Some(_) => prepared.answer(key, None),
                    None => {
                        app.overlay.open(form);
                        return Ok(true);
                    }
                }
                proceed(app, form, prepared)
            }));
    } else if let Some(question) = prepared.copy_question() {
        let text = vec!["The project's copy patterns match this many ignored files.".into()];
        let note = "They come from the main checkout.";
        let choices = vec![('c', "Copy"), ('s', "Skip files")];
        app.overlay.open(Ask::new(
            question,
            note,
            text,
            choices,
            move |app, choice| {
                let Some(choice) = choice else {
                    app.overlay.open(form);
                    return Ok(true);
                };
                prepared.answer_copy(choice == 0);
                proceed(app, form, prepared)
            },
        ));
    } else {
        form.create(prepared);
        app.overlay.open(form);
    }
    Ok(true)
}

impl Overlay for Form {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        ui::add::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        if self.busy() {
            // Git cannot stop half way. The copy after it can.
            let stop = match &event {
                Event::Key(k) => k.code == Key::Esc,
                Event::Mouse(m) => {
                    m.kind == MouseEventKind::Down(MouseButton::Left)
                        && app.layout.hit((m.column, m.row).into()) == Some(Action::Cancel)
                }
                _ => false,
            };
            if stop && let Some(Work::Create(_, progress, _)) = &self.work {
                progress.cancel.store(true, Relaxed);
            }
            return Ok(Flow::Stay);
        }
        if matches!(&event, Event::Key(k) if k.code == Key::Esc) {
            return Ok(Flow::Close);
        }
        if app.layout.body.is_empty() {
            return Ok(Flow::Stay);
        }
        match event {
            Event::Paste(text) => {
                // An instruction often has several lines. One field shows one.
                let text = match self.field {
                    Field::Prompt => text.trim().replace(['\r', '\n', '\t'], " "),
                    _ => text,
                };
                if let Some(input) = self.input() {
                    let result = input.insert(&text).map(|()| Edit::Changed);
                    self.edited(result);
                }
            }
            Event::Key(k) => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Char('c') if ctrl => return Ok(Flow::Close),
                    Key::Tab | Key::Down => self.step(true),
                    Key::BackTab | Key::Up => self.step(false),
                    Key::Enter if k.kind == KeyEventKind::Press => {
                        return Ok(self.choose(app, Action::Submit));
                    }
                    _ if crate::keys::new_worktree::EXISTING.pressed(&k) => {
                        let next = !self.request.existing;
                        return Ok(self.choose(app, Action::Existing(next)));
                    }
                    Key::Left | Key::Right | Key::Char(' ') if self.field == Field::Agent => {
                        self.cycle_agent(k.code != Key::Left);
                    }
                    _ => {
                        if let Some(input) = self.input() {
                            let result = input.key(&k);
                            self.edited(result);
                        }
                    }
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                if let Some(action) = app.layout.hit((m.column, m.row).into()) {
                    return Ok(self.choose(app, action));
                }
            }
            _ => (),
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let mut changed = None;
        if let Some(Ok((settings, agents))) = self.load.as_ref().map(mpsc::Receiver::try_recv) {
            self.load = None;
            self.settings = Some(settings);
            let chosen = self.agent.map(|i| self.agents[i].clone());
            self.agents = agents;
            if let Some(agent) = chosen {
                let at = self.agents.iter().position(|a| a.id == agent.id);
                self.agent = at.or_else(|| {
                    self.agents.push(agent);
                    Some(self.agents.len() - 1)
                });
            }
            changed = Some(Flow::Stay);
        }
        let error = match self.work.as_ref() {
            None => return changed,
            Some(Work::Prepare(reply)) => match reply.try_recv() {
                Ok(Ok(prepared)) => {
                    let form = self.take();
                    return Some(Flow::then(|app| proceed(app, form, prepared)));
                }
                Ok(Err(e)) => e,
                Err(mpsc::TryRecvError::Empty) => return changed,
                Err(_) => "Could not read the project".into(),
            },
            Some(Work::Create(reply, progress, plan)) => match reply.try_recv() {
                Ok(Ok(created)) => return Some(reveal(created)),
                Ok(Err(e)) => e,
                Err(mpsc::TryRecvError::Empty) => {
                    if let Some(text) = progress.text(plan)
                        && self.status != text
                    {
                        self.status = text;
                        changed = Some(Flow::Stay);
                    }
                    return changed;
                }
                Err(_) => "Creation interrupted. Check your worktrees.".into(),
            },
        };
        self.work = None;
        self.error = Some(clean(&error.replace('\n', " ")));
        Some(Flow::Stay)
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
