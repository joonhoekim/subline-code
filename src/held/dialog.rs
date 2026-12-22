//! **Run setup** in a worktree that has files held back: look, ask, then copy
//! them and start the setup command. Threads do the slow parts.
use crate::{
    Action, App,
    include::{self, Plan, Progress},
    overlay::{Flow, Overlay},
    project_settings::{Script, Settings, Stores},
    projects::Tree,
    sessions::clean,
    setup::{self, After},
    ui::{self, Layout},
    widgets::Ask,
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed, mpsc},
    thread,
};

pub struct Context {
    tree: Tree,
    settings: Settings,
    /// None when the project has no setup command.
    command: Option<String>,
    plan: Plan,
}

#[derive(Default)]
pub struct Done {
    session: Option<u64>,
    notes: Vec<String>,
}

type Reply<T> = mpsc::Receiver<Result<T, String>>;

pub enum Dialog {
    Looking(Reply<Context>),
    Copying {
        reply: Reply<Done>,
        progress: Arc<Progress>,
        plan: Plan,
        shown: String,
    },
}

impl Dialog {
    pub fn new(tree: Tree, from: PathBuf, stores: Stores) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let look = || {
                let settings = stores.load(&tree.project);
                let command = match settings.script("setup") {
                    Script::Ready(text) => Some(text),
                    Script::None => None,
                    Script::Unapproved(_) => return Err(setup::UNAPPROVED.into()),
                };
                let plan = super::plan(&from, &settings)?;
                Ok(Context {
                    tree,
                    settings,
                    command,
                    plan,
                })
            };
            let _ = tx.send(look());
        });
        Self::Looking(rx)
    }
}

fn ask(app: &mut App, context: Context) -> Result<bool, String> {
    let plan = &context.plan;
    if plan.is_empty() {
        if context.command.is_none() {
            return Err(setup::MISSING.into());
        }
        work(app, context, false);
        return Ok(true);
    }
    let mut text = super::names(plan);
    let mut choices = vec![('c', "Copy")];
    if let Some(command) = &context.command {
        text.extend([String::new(), "Then this setup command runs:".into()]);
        text.extend(command.lines().map(str::to_owned));
        choices = vec![('c', "Copy and run"), ('s', "Only run")];
    }
    let title = format!("Copy {} into a fork's code?", plan.summary());
    let note = "They can hold secrets. Read the commits first.";
    app.overlay
        .open(Ask::new(title, note, text, choices, |app, choice| {
            if let Some(choice) = choice {
                work(app, context, choice == 0);
            }
            Ok(true)
        }));
    Ok(true)
}

fn work(app: &mut App, context: Context, copy: bool) {
    let progress = Arc::new(Progress::default());
    let shared = progress.clone();
    let plan = context.plan.clone();
    let (tx, reply) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(run(context, copy, &shared));
    });
    app.overlay.open(Dialog::Copying {
        reply,
        progress,
        plan,
        shown: if copy { "Copying…" } else { "Starting…" }.into(),
    });
}

fn run(context: Context, copy: bool, progress: &Arc<Progress>) -> Result<Done, String> {
    let root = &context.tree.root;
    let mut done = Done::default();
    if copy {
        let notes = include::copy(&context.plan, root, progress)?;
        done.notes = include::notes(notes);
        done.notes.extend(super::clear(root).err());
    }
    if let Some(command) = &context.command {
        let id = setup::start(&context.tree, &context.settings, command, &After::Shell)?;
        done.session = Some(id);
    } else {
        done.notes.insert(0, "Files copied".into());
    }
    Ok(done)
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let status = match self {
            Self::Looking(_) => "Looking for files that were left out…",
            Self::Copying { shown, .. } => shown,
        };
        ui::ask::progress(f, layout, "Run setup", status, true);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let stop = match event {
            Event::Key(k) => k.code == Key::Esc,
            Event::Mouse(m) => {
                m.kind == MouseEventKind::Down(MouseButton::Left)
                    && app.layout.hit((m.column, m.row).into()) == Some(Action::Cancel)
            }
            _ => false,
        };
        match self {
            Self::Looking(_) if stop => return Ok(Flow::Close),
            Self::Copying { progress, .. } if stop => progress.cancel.store(true, Relaxed),
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self {
            Self::Looking(reply) => {
                let result = match reply.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => return None,
                    Err(_) => Err("Could not look for the files".into()),
                    Ok(result) => result,
                };
                Some(Flow::then(|app| {
                    ask(app, result.map_err(|e| clean(&e.replace('\n', " ")))?)
                }))
            }
            Self::Copying {
                reply,
                progress,
                plan,
                shown,
            } => {
                let result = match reply.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => {
                        let text = progress.text(plan).filter(|text| text != shown)?;
                        *shown = text;
                        return Some(Flow::Stay);
                    }
                    Err(_) => Err("The copy was interrupted".into()),
                    Ok(result) => result,
                };
                Some(Flow::then(|app| {
                    let done = result.map_err(|e| clean(&e.replace('\n', " ")))?;
                    if let Some(id) = done.session {
                        app.open_started(id, None);
                    }
                    if !done.notes.is_empty() {
                        app.error = Some(clean(&done.notes.join("  ·  ").replace('\n', " ")));
                    }
                    Ok(true)
                }))
            }
        }
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}
