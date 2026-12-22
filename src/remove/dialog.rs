//! The removal in the window: look, ask, work. Threads do the slow parts.
use super::{
    Choice, Failure, Progress, Report, look,
    look::{Kind, Loss},
    run,
};
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    project_settings::{Script, Settings, Stores},
    projects::Tree,
    sessions::clean,
    tasks,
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

/// Everything the steps hand on.
pub struct Context {
    stores: Stores,
    settings: Settings,
    state: PathBuf,
    report: Report,
}

type Looked = Result<Context, String>;

pub enum Dialog {
    Looking(Tree, mpsc::Receiver<Looked>),
    Working {
        reply: mpsc::Receiver<(Context, Choice, Result<Vec<String>, Failure>)>,
        progress: Arc<Progress>,
        shown: String,
        name: String,
    },
}

impl Dialog {
    pub fn new(tree: &Tree, stores: Stores) -> Self {
        let (tx, rx) = mpsc::channel();
        let target = tree.clone();
        thread::spawn(move || {
            let look = || {
                let state = tasks::state_dir().map_err(|e| e.to_string())?;
                #[cfg(test)]
                let state = stores.state_dir().unwrap_or(state);
                let settings = stores.load(&target.project);
                let report = look(&target.root, Some(&target.project), &settings, &state)?;
                Ok(Context {
                    stores,
                    settings,
                    state,
                    report,
                })
            };
            let _ = tx.send(look());
        });
        Self::Looking(tree.clone(), rx)
    }

    pub fn title(&self) -> String {
        match self {
            Self::Looking(tree, _) => format!("Remove worktree {}", clean(&tree.branch)),
            Self::Working { name, .. } => format!("Remove worktree {name}"),
        }
    }

    pub fn status(&self) -> &str {
        match self {
            Self::Looking(..) => "Looking for unsaved work…",
            Self::Working { shown, .. } => shown,
        }
    }

    /// Only the archive command can stop half way.
    pub fn stops(&self) -> bool {
        matches!(self, Self::Looking(..)) || self.status().contains("archive")
    }
}

/// The word on the button. A session that ends discards no work.
pub(super) fn verb(losses: &[Loss]) -> &'static str {
    match losses.iter().all(|loss| loss.kind == Kind::Sessions) {
        true => "Remove",
        false => "Discard",
    }
}

fn ask(app: &mut App, context: Context) {
    let report = &context.report;
    let branch = report.branch.is_some() && !report.leftover;
    let mut text = report.lines(false);
    let safe = text.is_empty();
    if safe {
        text.push("Nothing is lost.".into());
    }
    text.extend(report.notes(report.resumed_branch));
    let mut choices = vec![('r', verb(&report.losses(false)))];
    if branch {
        let lost = report.losses(true).len() > report.losses(false).len();
        text.push(String::new());
        text.push(if lost {
            "b also deletes the branch, and shows its commits first.".into()
        } else {
            "b also deletes the branch. Its commits are elsewhere.".into()
        });
        choices.push(('b', "With branch"));
    }
    let title = format!("Remove worktree {}?", clean(&report.tree.branch));
    let note = clean(&report.tree.root.to_string_lossy());
    app.overlay
        .open(Ask::new(title, note, text, choices, move |app, choice| {
            if let Some(i) = choice {
                let delete_branch = i == 1 || context.report.resumed_branch;
                let mut losses = context.report.losses(true);
                let named = context.report.losses(false);
                losses.retain(|l| named.iter().all(|n| n.kind != l.kind));
                match losses.pop() {
                    Some(loss) if delete_branch => confirm_branch(app, context, loss),
                    _ => archive(app, context, delete_branch),
                }
            }
            Ok(true)
        }));
}

/// Name the commits that go with the branch.
fn confirm_branch(app: &mut App, context: Context, loss: Loss) {
    let branch = context.report.branch.as_deref().unwrap_or_default();
    let title = format!("Delete branch {} too?", clean(branch));
    let mut text = vec![loss.title];
    text.extend(loss.items);
    let choices = vec![('d', "Delete")];
    let note = "These commits would be lost.";
    app.overlay
        .open(Ask::new(title, note, text, choices, move |app, choice| {
            match choice {
                Some(_) => archive(app, context, true),
                None => ask(app, context),
            }
            Ok(true)
        }));
}

/// The archive command of a repository needs the user's consent first.
fn archive(app: &mut App, mut context: Context, delete_branch: bool) {
    let mut choice = Choice {
        delete_branch,
        ..Choice::default()
    };
    match context.settings.script("archive") {
        _ if context.report.leftover || context.report.missing => work(app, context, choice),
        Script::None => work(app, context, choice),
        Script::Ready(text) => {
            choice.archive = Some(text);
            work(app, context, choice);
        }
        Script::Unapproved(text) => {
            let lines = text.lines().map(str::to_owned).collect();
            let note = "In .slc.toml. Runs before the removal.";
            let choices = vec![('a', "Approve"), ('s', "Skip")];
            app.overlay.open(Ask::new(
                "Run this archive command?",
                note,
                lines,
                choices,
                move |app, answer| {
                    match answer {
                        Some(0) => {
                            let project = &context.report.tree.project;
                            context.stores.approve(project, "archive", &text)?;
                            context.settings = context.stores.load(project);
                            choice.archive = Some(text);
                            work(app, context, choice);
                        }
                        Some(_) => work(app, context, choice),
                        None => ask(app, context),
                    }
                    Ok(true)
                },
            ));
        }
    }
}

fn work(app: &mut App, context: Context, choice: Choice) {
    let progress = Arc::new(Progress::default());
    let name = clean(&context.report.tree.branch);
    let (tx, reply) = mpsc::channel();
    let shared = progress.clone();
    thread::spawn(move || {
        let Context {
            report,
            settings,
            state,
            ..
        } = &context;
        let result = run(report, &choice, settings, state, &shared);
        let _ = tx.send((context, choice, result));
    });
    app.overlay.open(Dialog::Working {
        reply,
        progress,
        shown: "Removing…".into(),
        name,
    });
}

fn done(
    app: &mut App,
    context: Context,
    choice: Choice,
    result: Result<Vec<String>, Failure>,
) -> Result<bool, String> {
    let tree = &context.report.tree;
    match result {
        Ok(notes) => {
            // Another worktree can come to the same path.
            app.labels.edit(&tree.root, crate::labels::Edit::Forget);
            // The main checkout is the natural place to go on.
            if app
                .trees
                .get(app.selected)
                .is_some_and(|w| w.tree.root == tree.root)
                && let Some(main) = app.trees.iter().position(|w| w.tree.root == tree.project)
            {
                app.switch(main)?;
            }
            app.rediscover()?;
            app.error = (!notes.is_empty()).then(|| clean(&notes.join("  ·  ")));
        }
        Err(Failure::Changed(what)) => {
            // Show the new state instead of the decision about the old one.
            app.error = Some(what);
            app.overlay.open(Dialog::new(tree, context.stores.clone()));
        }
        Err(Failure::Archive(output)) => {
            let text = output.lines().map(clean).collect();
            let choices = vec![('t', "Try again"), ('s', "Skip it")];
            app.overlay.open(Ask::new(
                "The archive command failed",
                "The worktree is still there.",
                text,
                choices,
                move |app, answer| {
                    match answer {
                        Some(0) => work(app, context, choice),
                        Some(_) => work(
                            app,
                            context,
                            Choice {
                                archive: None,
                                ..choice
                            },
                        ),
                        None => {}
                    }
                    Ok(true)
                },
            ));
        }
        Err(Failure::Other(e)) => {
            app.rediscover()?;
            return Err(clean(&e.replace('\n', " ")));
        }
    }
    Ok(true)
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        ui::ask::progress(f, layout, &self.title(), self.status(), self.stops());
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
            Self::Looking(..) if stop => return Ok(Flow::Close),
            Self::Working { progress, .. } if stop => progress.cancel.store(true, Relaxed),
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self {
            Self::Looking(_, reply) => {
                let result = match reply.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => return None,
                    Err(_) => Err("Could not look at the worktree".into()),
                };
                Some(Flow::then(|app| {
                    ask(app, result?);
                    Ok(true)
                }))
            }
            Self::Working {
                reply,
                progress,
                shown,
                ..
            } => match reply.try_recv() {
                Ok((context, choice, result)) => {
                    Some(Flow::then(|app| done(app, context, choice, result)))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let step = progress.step.lock().unwrap().clone();
                    if step.is_empty() || step == *shown {
                        return None;
                    }
                    *shown = step;
                    Some(Flow::Stay)
                }
                Err(_) => Some(Flow::then(|_| Err("The removal was interrupted".into()))),
            },
        }
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}
