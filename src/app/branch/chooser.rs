//! A list to search: the branch to switch to, the one to compare with, or
//! the place of a first push.
use super::*;
use crate::{
    branch::{
        Target, commits, list,
        list::Branch,
        short,
        task::{Start, check_name},
    },
    overlay::{Flow, Overlay},
    theme,
    ui::{ClearOverlay, Layout, cut, inset, row, strip},
    widgets::{Finder, Reply},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};
use unicode_width::UnicodeWidthStr;

enum Rows {
    Switch(Vec<Branch>),
    /// The first row is the default. The others follow it.
    Compare(Vec<Branch>),
    Push(Vec<Target>),
}

/// The repository is looked at again too, as the tab can lag behind it.
type Found = (Vec<Branch>, Snapshot);

pub struct Chooser {
    root: PathBuf,
    shown: Arc<Snapshot>,
    title: String,
    button: &'static str,
    rows: Rows,
    finder: Finder,
    /// Branches are read by a thread, since there can be thousands.
    reading: Option<Receiver<Result<Found, String>>>,
    error: Option<String>,
}

impl App {
    fn open_chooser(
        &mut self,
        root: PathBuf,
        shown: Arc<Snapshot>,
        title: String,
        button: &'static str,
        rows: Rows,
    ) {
        let mut chooser = Chooser {
            root: root.clone(),
            shown,
            title,
            button,
            finder: Finder::new(vec![]),
            reading: None,
            rows,
            error: None,
        };
        if matches!(chooser.rows, Rows::Push(_)) {
            chooser.fill();
        } else {
            let (send, receive) = mpsc::channel();
            let old = chooser.shown.clone();
            std::thread::spawn(move || {
                let read = || Ok((list::read(&root)?, inspect(&root, Some(&old))?));
                let _ = send.send(read());
            });
            chooser.reading = Some(receive);
        }
        self.overlay.open(chooser);
    }

    pub(super) fn choose_branch(&mut self, root: PathBuf, shown: Arc<Snapshot>) {
        let title = "Switch branch".to_owned();
        self.open_chooser(root, shown, title, "Switch", Rows::Switch(vec![]));
    }

    pub(super) fn choose_base(&mut self, root: PathBuf, shown: Arc<Snapshot>) {
        let title = format!("Compare {} with", shown.branch.as_deref().unwrap_or("HEAD"));
        self.open_chooser(root, shown, title, "Compare", Rows::Compare(vec![]));
    }

    pub(super) fn choose_target(&mut self, root: PathBuf, shown: Arc<Snapshot>, all: Vec<Target>) {
        let count = commits(shown.outgoing.count);
        let title = format!(
            "Push {count} of {} to",
            shown.branch.as_deref().unwrap_or("HEAD")
        );
        self.open_chooser(root, shown, title, "Push", Rows::Push(all));
    }
}

impl Chooser {
    fn fill(&mut self) {
        let home = std::env::var("HOME").unwrap_or_default();
        let place = |p: &Path| {
            let path = p.to_string_lossy();
            match path.strip_prefix(&home).filter(|_| !home.is_empty()) {
                Some(rest) => format!("~{rest}"),
                None => path.into_owned(),
            }
        };
        let rows: Vec<String> = match &self.rows {
            Rows::Switch(all) => all
                .iter()
                .map(|b| match &b.place {
                    Some(at) => format!("{} · open in {}", b.name(), place(at)),
                    None if b.local.is_some() => {
                        format!("{} · on the remote · {}", b.name(), b.age)
                    }
                    None => format!("{} · {}", b.name(), b.age),
                })
                .collect(),
            Rows::Compare(all) => {
                let names = all.iter().map(|b| format!("{} · {}", b.name(), b.age));
                let first = "The default branch".to_owned();
                [first].into_iter().chain(names).collect()
            }
            Rows::Push(all) => {
                let up = self.shown.upstream.as_ref();
                let words = |t: &Target| {
                    let follows = up.is_some_and(|u| (&u.remote, &u.name) == (&t.remote, &t.name));
                    let what = match (&t.tip, follows) {
                        (_, true) => "the upstream",
                        (Some(_), _) => "exists there",
                        (None, _) => "a new branch there",
                    };
                    format!("{} · {what}", t.label())
                };
                all.iter().map(words).collect()
            }
        };
        self.finder.replace(rows.iter().map(|r| clean(r)).collect());
    }

    /// The name typed, when a branch could have it.
    fn name(&self) -> Option<String> {
        let Rows::Switch(all) = &self.rows else {
            return None;
        };
        let name = self.finder.query().trim().replace(' ', "-");
        let taken = all.iter().any(|b| b.full == format!("refs/heads/{name}"));
        (!name.is_empty() && !taken && self.reading.is_none()).then_some(name)
    }

    fn create(&mut self) -> Result<Flow, String> {
        let Some(name) = self.name() else {
            return Err("Type a name for the new branch first".into());
        };
        check_name(&self.root, &name)?;
        let (root, shown) = (self.root.clone(), self.shown.clone());
        Ok(Flow::then(move |app| {
            app.ask_start(root, shown, name);
            Ok(true)
        }))
    }

    fn choose(&mut self, row: usize) -> Result<Flow, String> {
        let (root, shown) = (self.root.clone(), self.shown.clone());
        let task = match &self.rows {
            Rows::Push(all) => {
                let to = all.get(row).ok_or("Choose a row")?.clone();
                if let Some(up) = &shown.upstream
                    && up.name == to.name
                    && up.remote == to.remote
                    && shown.incoming.count > 0
                {
                    return Err(format!(
                        "{} has commits that are not here. Pull first",
                        to.label()
                    ));
                }
                Task::Push(to)
            }
            Rows::Compare(all) => {
                let choice = row.checked_sub(1).and_then(|i| all.get(i));
                Task::Compare(choice.map(|b| b.full.clone()))
            }
            Rows::Switch(all) => {
                let branch = all.get(row).ok_or("Choose a branch")?;
                let name = branch.name().to_owned();
                if shown.branch.as_ref() == Some(&name) && branch.local.is_none() {
                    return Ok(Flow::Close);
                }
                if let Some(place) = branch.place.clone() {
                    // Git allows a branch in one worktree only.
                    let place = place.canonicalize().unwrap_or(place);
                    return Ok(Flow::then(move |app| app.reveal(place).map(|()| true)));
                }
                let start = match &branch.local {
                    None => Start::Local(name),
                    Some(local) => {
                        let full = format!("refs/heads/{local}");
                        if all.iter().any(|b| b.full == full) {
                            return Err(format!(
                                "{local} exists here and does not follow {}. Switch to it, or type another name",
                                short(&branch.full)
                            ));
                        }
                        Start::Remote {
                            full: branch.full.clone(),
                            name: local.clone(),
                        }
                    }
                };
                return Ok(Flow::then(move |app| {
                    app.ask_switch(root, shown, start).map(|()| true)
                }));
            }
        };
        Ok(Flow::then(move |app| {
            app.start_shown(&root, task, shown).map(|()| true)
        }))
    }
}

impl Overlay for Chooser {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        layout.targets.clear();
        let p = theme::get();
        let a = f.area();
        let width = a.width.min(84);
        let wanted = if matches!(self.rows, Rows::Push(_)) {
            10
        } else {
            24
        };
        let height = a.height.min(wanted);
        let dialog = Rect::new(a.x + (a.width - width) / 2, a.y, width, height);
        f.render_widget(ClearOverlay, dialog);
        let block = Block::bordered()
            .title(format!(" {} ", clean(&self.title)))
            .border_style(Style::new().fg(p.mint));
        f.render_widget(block.bg(p.side), dialog);
        let r = inset(dialog, 2, 1);
        let list = Rect::new(r.x, r.y, r.width, r.height - 2);
        if self.reading.is_some() {
            row(f, list, 0, "Reading the branches…".fg(p.muted));
        } else {
            self.finder.draw(f, layout, list, Action::Choice);
        }
        let error = self.error.as_ref().or(app.error.as_ref());
        if let Some(error) = error {
            row(f, r, r.height - 2, clean(error).fg(p.red));
        } else if matches!(self.rows, Rows::Switch(_)) {
            let hint = "Type to search, or a name for a new branch";
            row(f, r, r.height - 2, hint.fg(p.muted));
        }
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let size = self.button.width() as u16 + 8;
        let x = bar.width.saturating_sub(size);
        layout.shortcut(
            f,
            cut(bar, x, size),
            "Enter",
            self.button,
            true,
            Action::Submit,
        );
        if self.name().is_some() {
            let area = cut(bar, 13, 20.min(x.saturating_sub(14)));
            let new = Action::Branch(BranchAction::New);
            let key = crate::keys::switch::NEW.key();
            let fits = usize::from(area.width) >= key.width() + 14;
            let key = if fits { key } else { String::new() };
            layout.shortcut(f, area, &key, "New branch", false, new);
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        let action = match &event {
            Event::Key(k) => {
                let control = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Esc => Some(Action::Cancel),
                    Key::Char('c') if control => Some(Action::Cancel),
                    _ if crate::keys::switch::NEW.pressed(k) => {
                        Some(Action::Branch(BranchAction::New))
                    }
                    Key::Enter => Some(Action::Submit),
                    _ => None,
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        match action {
            Some(Action::Cancel) => Ok(Flow::Close),
            Some(Action::Branch(BranchAction::New)) => self.create(),
            Some(Action::Choice(row)) => self.choose(row),
            Some(Action::Submit) => match self.finder.selected() {
                Some(row) => self.choose(row),
                None => self.create(),
            },
            _ => {
                let _: Reply = self.finder.event(&event);
                Ok(Flow::Stay)
            }
        }
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let result = match self.reading.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("The branches could not be read".into()),
        };
        self.reading = None;
        match result {
            Ok((found, shown)) => {
                if shown.branch != self.shown.branch || shown.operation.is_some() {
                    let text = "The worktree changed. Close this list and look at it";
                    self.error = Some(text.into());
                    return Some(Flow::Stay);
                }
                self.shown = Arc::new(shown);
                let own = self
                    .shown
                    .branch
                    .as_ref()
                    .map(|b| format!("refs/heads/{b}"));
                let mut found = found;
                match &mut self.rows {
                    Rows::Switch(all) => {
                        found.retain(|b| Some(&b.full) != own.as_ref());
                        *all = found;
                    }
                    Rows::Compare(all) => {
                        found.retain(|b| Some(&b.full) != own.as_ref());
                        *all = found;
                    }
                    Rows::Push(_) => {}
                }
                self.fill();
            }
            Err(error) => self.error = Some(error),
        }
        Some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.reading.is_some()
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
