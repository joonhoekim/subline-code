//! Ask once for all that were picked, then remove one after the other.
use super::{Dialog, Looked};
use crate::{
    Action, App,
    labels::Edit,
    overlay::{Flow, Overlay},
    project_settings::Script,
    remove::{self, Choice, Failure, Kind, Progress},
    sessions::clean,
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

fn count(n: usize) -> String {
    format!("{n} worktree{}", if n == 1 { "" } else { "s" })
}

/// Whether the branch can go as well. Its commits are elsewhere, or after a
/// squash merge at least their changes.
fn spare(looked: &Looked) -> bool {
    let report = &looked.report;
    let mut losses = report.losses(true).into_iter();
    report.branch.is_some() && losses.all(|loss| loss.kind == Kind::Commits && report.has_landed())
}

pub fn ask(app: &mut App, looked: Vec<(String, Looked)>) {
    let mut text = vec![];
    for (name, looked) in &looked {
        let report = &looked.report;
        text.push(name.clone());
        if report.missing {
            text.push("  Its folder is not there. Git forgets the worktree.".into());
        }
        if let Some(names) = report.strays() {
            text.push(format!("  Ignored files go too: {names}"));
        }
        if report.stashes() > 0 {
            let n = report.stashes();
            let stashes = if n == 1 {
                "stash stays"
            } else {
                "stashes stay"
            };
            text.push(format!("  {n} {stashes} in the repository"));
        }
    }
    text.push(String::new());
    let strays = looked.iter().any(|(_, l)| !l.report.stray.is_empty());
    text.push(if strays {
        "Nothing else is lost.".into()
    } else {
        "Nothing is lost.".into()
    });
    let mut choices = vec![('r', "Remove")];
    let spares = looked.iter().filter(|(_, l)| spare(l)).count();
    if spares > 0 {
        text.push(if spares == looked.len() {
            "b also deletes the branches. Their commits or changes are elsewhere.".into()
        } else {
            let rest = looked.len() - spares;
            format!("b also deletes {spares} branches. {rest} with commits of their own stay.")
        });
        choices.push(('b', "With branches"));
    }
    let title = format!("Remove {}?", count(looked.len()));
    let note = "Their folders go. The branches stay unless you say so.";
    app.overlay
        .open(Ask::new(title, note, text, choices, move |app, choice| {
            if let Some(choice) = choice {
                return work(app, looked, choice == 1);
            }
            Ok(true)
        }));
}

enum News {
    Starts(usize, String),
    Gone(PathBuf, Vec<String>),
    Stays(PathBuf, String),
}

struct Working {
    news: mpsc::Receiver<News>,
    progress: Arc<Progress>,
    total: usize,
    at: usize,
    /// How many are gone or could not go.
    handled: usize,
    name: String,
    gone: Vec<PathBuf>,
    notes: Vec<String>,
    stays: Vec<(PathBuf, String)>,
}

fn work(app: &mut App, mut looked: Vec<(String, Looked)>, branches: bool) -> Result<bool, String> {
    let state = app.stores.state_dir().ok_or("No state directory")?;
    // The look was a while ago, and something may run there since.
    let mut stays = vec![];
    looked.retain(|(name, looked)| {
        let root = &looked.report.tree.root;
        let why = app.works_in(root);
        stays.extend(why.map(|why| (root.clone(), format!("{name} · {why}"))));
        why.is_none()
    });
    app.listing.clear_marks();
    let progress = Arc::new(Progress::default());
    let (send, news) = mpsc::channel();
    let total = looked.len();
    let shared = progress.clone();
    thread::spawn(move || {
        for (i, (name, looked)) in looked.into_iter().enumerate() {
            if shared.cancel.load(Relaxed) {
                return;
            }
            let _ = send.send(News::Starts(i, name.clone()));
            let archive = match looked.settings.script("archive") {
                Script::Ready(text) => Some(text),
                _ => None,
            };
            let choice = Choice {
                delete_branch: branches && spare(&looked),
                archive,
                inherit: false,
            };
            let root = looked.report.tree.root.clone();
            let result = remove::run(&looked.report, &choice, &looked.settings, &state, &shared);
            let news = match result {
                Ok(notes) => News::Gone(root, notes),
                Err(Failure::Changed(e) | Failure::Other(e)) => {
                    News::Stays(root, format!("{name} · {e}"))
                }
                Err(Failure::Archive(e)) => {
                    let line = e.lines().next().unwrap_or_default();
                    let why = format!("{name} · its archive command failed · {line}");
                    News::Stays(root, why)
                }
            };
            if send.send(news).is_err() {
                return;
            }
        }
    });
    app.overlay.open(Working {
        news,
        progress,
        total,
        at: 0,
        handled: 0,
        name: String::new(),
        gone: vec![],
        notes: vec![],
        stays,
    });
    Ok(true)
}

fn done(
    app: &mut App,
    gone: Vec<PathBuf>,
    mut notes: Vec<String>,
    stays: Vec<(PathBuf, String)>,
    skipped: usize,
) -> Result<bool, String> {
    for root in &gone {
        app.labels.edit(root, Edit::Forget);
    }
    // The main checkout is the natural place to go on.
    if let Some(w) = app.trees.get(app.selected)
        && gone.contains(&w.tree.root)
        && let Some(main) = app.roots.iter().position(|r| *r == w.tree.project)
    {
        app.switch(main)?;
    }
    app.rediscover()?;
    if skipped > 0 {
        notes.insert(0, format!("Stopped. {} left as they were", count(skipped)));
    }
    if !notes.is_empty() {
        app.error = Some(clean(&notes.join("  ·  ")));
    }
    if !stays.is_empty() {
        let title = format!("{} could not be removed", count(stays.len()));
        let note = format!("{} removed.", count(gone.len()));
        let lines = stays.iter().map(|(_, why)| clean(&why.replace('\n', " ")));
        let roots: Vec<_> = stays.iter().map(|(root, _)| root.clone()).collect();
        let ask = Ask::new(
            title,
            note,
            lines.collect(),
            vec![('l', "Look again")],
            move |app, choice| {
                if choice.is_some() {
                    let dialog = Dialog::of(app, &roots);
                    app.overlay.open(dialog);
                }
                Ok(true)
            },
        );
        app.overlay.open(ask);
    }
    Ok(true)
}

impl Overlay for Working {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let title = format!("Removing {} of {}", self.at + 1, self.total);
        let stopping = self.progress.cancel.load(Relaxed);
        let text = if stopping {
            "Stopping after this one…"
        } else {
            &self.name
        };
        ui::ask::progress(f, layout, &title, text, !stopping);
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
        if stop {
            self.progress.cancel.store(true, Relaxed);
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let mut changed = false;
        loop {
            match self.news.try_recv() {
                Ok(News::Starts(at, name)) => (self.at, self.name) = (at, name),
                Ok(News::Gone(root, notes)) => {
                    self.handled += 1;
                    self.gone.push(root);
                    self.notes.extend(notes);
                }
                Ok(News::Stays(root, why)) => {
                    self.handled += 1;
                    self.stays.push((root, why));
                }
                Err(mpsc::TryRecvError::Empty) => return changed.then_some(Flow::Stay),
                Err(_) => {
                    let gone = std::mem::take(&mut self.gone);
                    let notes = std::mem::take(&mut self.notes);
                    let stays = std::mem::take(&mut self.stays);
                    let skipped = self.total - self.handled;
                    let flow = move |app: &mut App| done(app, gone, notes, stays, skipped);
                    return Some(Flow::then(flow));
                }
            }
            changed = true;
        }
    }

    fn waits(&self) -> bool {
        true
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}
