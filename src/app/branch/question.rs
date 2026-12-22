//! What the user reads before a branch is rewritten, joined with another one
//! or returned to where it was. Each names the commits and files it is about,
//! and the answer applies to exactly these.
use super::*;
use crate::{
    app::staging::files,
    branch::{Commit, Fate, Range, commits, conflict::Conflict, operation, short, task::place},
    overlay::Flow,
    widgets::{Ask, Confirm},
};

/// One line for each commit, and one for those that are only counted.
fn list(text: &mut Vec<String>, range: &Range, line: impl Fn(&Commit) -> String) {
    text.extend(range.commits.iter().map(|c| clean(&line(c))));
    let more = range.count.saturating_sub(range.commits.len());
    if more > 0 {
        text.push(format!("  and {more} more"));
    }
}

fn plain(c: &Commit) -> String {
    format!("  {} {} · {}", c.short, c.subject, c.author)
}

/// Where a commit that a force push removes comes from.
fn origin(c: &Commit) -> &'static str {
    match c.fate {
        Fate::Same => "same change stays",
        Fate::Earlier if c.own => "was here before",
        Fate::Earlier => "was here before, NOT YOURS",
        Fate::Foreign | Fate::Unknown => "NOT FROM HERE",
    }
}

impl App {
    /// Who else would see the files change.
    fn company(&self, root: &Path) -> Option<String> {
        let names = self.sessions_in(root);
        let more = names.len().saturating_sub(3);
        let mut list = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        if more > 0 {
            list += &format!(" and {more} more");
        }
        match names.len() {
            0 => None,
            1 => Some(format!("1 session works in these files: {list}")),
            n => Some(format!("{n} sessions work in these files: {list}")),
        }
    }

    /// Rebase or merge: show the commits of both sides.
    pub(super) fn ask_join(&mut self, root: &Path, with: With, failed: Option<String>) {
        let desk = self.branches.desk(root);
        let Some(shown) = desk.and_then(Desk::snapshot).cloned() else {
            return;
        };
        let branch = shown.branch.clone().unwrap_or_default();
        let (name, ours, theirs) = match with {
            With::Upstream => {
                let Some(up) = shown.known_upstream() else {
                    return;
                };
                // The upstream can differ from where a push goes, and only
                // the count is known then.
                let own = if shown.central() {
                    shown.outgoing.clone()
                } else {
                    Range::counted(shown.ahead)
                };
                (place(up), own, shown.incoming.clone())
            }
            With::Base => {
                let Some(base) = &shown.base else { return };
                (base.name().to_owned(), base.ours.clone(), base.new.clone())
            }
        };
        let mut text = vec![];
        if let Some(why) = failed {
            text.push(format!(
                "Not fetched, so this is as of the last time. {}",
                clean(&why)
            ));
            text.push(String::new());
        }
        text.push(format!("{} only on {branch}:", commits(ours.count)));
        list(&mut text, &ours, plain);
        text.push(String::new());
        text.push(format!("{} only on {name}:", commits(theirs.count)));
        list(&mut text, &theirs, plain);
        text.push(String::new());
        text.push(format!(
            "Rebase writes the {} of {branch} again on top of {name}.",
            commits(ours.count)
        ));
        let merges = operation::merges(&ours.commits);
        if merges > 0 {
            text.push(format!("It leaves out {merges} merge commits of {branch}."));
        }
        if let Some(to) = shown.target()
            && to.tip.is_some()
            && shown.outgoing.count < ours.count
        {
            text.push(format!(
                "{} already has some of them, so it needs a force push afterwards.",
                to.label()
            ));
        }
        text.push("Merge keeps both and adds a commit that joins them.".into());
        text.extend(self.company(root));
        let changed = shown.changed.len();
        let mut choices = vec![];
        if changed == 0 {
            choices.push(('r', "Rebase"));
        } else {
            text.push(format!(
                "Rebase needs a clean worktree. Commit or discard {} first.",
                files(changed)
            ));
        }
        choices.push(('m', "Merge"));
        let title = format!("Bring {name} into {branch}?");
        let root = root.to_owned();
        let ask = Ask::new(clean(&title), "", text, choices, move |app, choice| {
            let rebase = changed == 0 && choice == Some(0);
            if choice.is_some() {
                let task = if rebase {
                    Task::Rebase(with)
                } else {
                    Task::Merge(with)
                };
                app.start_shown(&root, task, shown)?;
            } else {
                app.answered(&root);
            }
            Ok(true)
        });
        // It comes when the fetch ends, and r is a key of the window too.
        self.overlay.open(ask.unexpected());
    }

    /// The question was dropped, so its hint is out of place.
    fn answered(&mut self, root: &Path) {
        if let Some(desk) = self.branches.desks.get_mut(root)
            && matches!(desk.report, Some(Report::Wait(_)))
        {
            desk.report = None;
        }
    }

    pub(super) fn ask_force(&mut self, root: PathBuf, shown: &Arc<Snapshot>) -> Result<(), String> {
        if matches!(shown.destination, Destination::Choose(_)) {
            return Err(
                "Git has no single place to push this branch to. Choose one with Push, or set push.default in a shell".into(),
            );
        }
        let to = shown.target().filter(|t| t.tip.is_some());
        let to = to.ok_or("There is no remote branch to replace")?.clone();
        if shown.lost.count == 0 {
            return Err(format!(
                "{} has nothing to replace. Push is enough",
                to.label()
            ));
        }
        if shown.outgoing.count == 0 {
            return Err(format!(
                "{} only has newer commits. Pull them. To remove them there, use a shell",
                to.label()
            ));
        }
        let others = shown.lost.others();
        if !shown.shared && others == 0 {
            self.ask_replace(root, shown.clone(), to);
            return Ok(());
        }
        let label = clean(&to.label());
        let mut text = vec![];
        if shown.shared {
            text.extend([
                format!("{label} is a branch that others build on."),
                String::new(),
                "A force push rewrites it for everybody. Their branches keep the old commits and bring them back with the next merge.".into(),
            ]);
        }
        if others > 0 {
            if shown.shared {
                text.push(String::new());
            }
            text.push(format!(
                "{label} loses {} of others, or from another place than this one:",
                commits(others)
            ));
            let listed = shown.lost.commits.iter().filter(|c| c.others());
            text.extend(listed.map(|c| clean(&plain(c))));
            let more = shown.lost.count - shown.lost.commits.len();
            if more > 0 {
                text.push(format!("  and {more} more that were not looked at"));
            }
            text.push(String::new());
            text.push("Go back and pull to keep them.".into());
        }
        let shown = shown.clone();
        let (title, choices) = if shown.shared {
            let title = format!("Rewrite the base branch {label}?");
            (title, vec![('w', "Rewrite it…")])
        } else {
            let title = format!("Remove the work of others from {label}?");
            (title, vec![('d', "Remove it…")])
        };
        self.overlay
            .open(Ask::new(title, "", text, choices, move |app, choice| {
                if choice.is_some() {
                    app.ask_replace(root, shown, to);
                }
                Ok(true)
            }));
        Ok(())
    }

    fn ask_replace(&mut self, root: PathBuf, shown: Arc<Snapshot>, to: branch::Target) {
        let label = clean(&to.label());
        let (lost, new) = (&shown.lost, &shown.outgoing);
        let mut text = vec![];
        text.push(format!("{} that {label} loses:", commits(lost.count)));
        list(&mut text, lost, |c| format!("{} · {}", plain(c), origin(c)));
        text.push(String::new());
        text.push(format!("{} that it gets:", commits(new.count)));
        list(&mut text, new, plain);
        text.push(String::new());
        text.push(format!(
            "The push is refused if {label} moves away from {} before it arrives.",
            to.tip
                .as_deref()
                .unwrap_or_default()
                .get(..8)
                .unwrap_or_default()
        ));
        let choices = vec![('f', "Force push")];
        let title = format!("Replace {} on {label}?", commits(lost.count));
        self.overlay
            .open(Ask::new(title, "", text, choices, move |app, choice| {
                if choice.is_some() {
                    app.start_shown(&root, Task::Force(to), shown)?;
                }
                Ok(true)
            }));
    }

    pub(super) fn ask_step(
        &mut self,
        root: PathBuf,
        shown: &Arc<Snapshot>,
        operation: &Operation,
        step: Step,
    ) {
        let (kind, what) = (operation.kind, operation.kind.name());
        let mut text = vec![];
        let title;
        let button;
        if step == Step::Skip {
            title = "Leave out this commit?".to_owned();
            button = "Skip";
            let at = operation
                .at
                .as_deref()
                .unwrap_or("The commit it stopped at");
            text.push(clean(at));
            text.push(String::new());
            text.push(format!("The {what} goes on without it."));
        } else {
            title = format!("Abort the {what}?");
            button = "Abort";
            let own = operation.branch.as_deref().unwrap_or("HEAD");
            let back = operation.back.as_deref().and_then(|b| b.get(..8));
            text.push(clean(&match back {
                Some(back) => format!("{own} goes back to {back}, where it was before."),
                None => format!("{own} stays at its last commit."),
            }));
            if operation.made > 0 {
                text.push(format!("{} made since then go.", commits(operation.made)));
            }
        }
        let lost = operation.loses(shown);
        if !lost.is_empty() {
            text.push(String::new());
            text.push(format!(
                "The changes in {} are lost, with every conflict resolved there:",
                files(lost.len())
            ));
            let names = lost.iter().take(500);
            text.extend(names.map(|p| format!("  {}", clean(&p.to_string_lossy()))));
            if lost.len() > 500 {
                text.push(format!("  and {} more", lost.len() - 500));
            }
        }
        let kept = shown.conflicts.len() + shown.changed.len() - lost.len();
        if kept > 0 {
            text.push(String::new());
            text.push(format!(
                "Changes in {} that were never staged stay.",
                files(kept)
            ));
        }
        if let Some(company) = self.company(&root) {
            text.push(String::new());
            text.push(company);
        }
        let key = if step == Step::Skip { 's' } else { 'a' };
        let (shown, choices) = (shown.clone(), vec![(key, button)]);
        self.overlay
            .open(Ask::new(title, "", text, choices, move |app, choice| {
                if choice.is_some() {
                    app.start_shown(&root, Task::Go(kind, step), shown)?;
                }
                Ok(true)
            }));
    }

    pub(super) fn ask_side(
        &mut self,
        root: PathBuf,
        shown: &Arc<Snapshot>,
        file: Conflict,
        side: Side,
    ) {
        let name = clean(&shown.sides[side as usize]);
        let title = if file.has(side) {
            format!("Take the whole file from {name}?")
        } else {
            format!("Delete the file, as on {name}?")
        };
        let shown = shown.clone();
        self.overlay.open(Confirm {
            title,
            note: if file.modules.iter().any(Option::is_some) {
                "Only the recorded commit changes. The files of the submodule stay.".into()
            } else {
                "The other side and edits made here are lost.".into()
            },
            items: vec![file.path.to_string_lossy().into_owned()],
            button: if file.has(side) { "Take" } else { "Delete" },
            run: Box::new(move |app| {
                let task = Task::Take(file.path.clone(), side);
                app.start_shown(&root, task, shown.clone())?;
                Ok(Flow::Close)
            }),
        });
    }

    /// Switch at once when nobody is affected, or say who and what is.
    pub(super) fn ask_switch(
        &mut self,
        root: PathBuf,
        shown: Arc<Snapshot>,
        start: branch::task::Start,
    ) -> Result<(), String> {
        use branch::task::Start;
        let (name, same) = match &start {
            Start::Local(name) | Start::Remote { name, .. } => (name.clone(), false),
            // The files stay as they are.
            Start::New { name, at, .. } => (name.clone(), Some(at) == shown.head.as_ref()),
        };
        let mut text = vec![];
        if !same && shown.loose.count > 0 {
            text.push(format!(
                "{} here on no branch. After the switch only the hash leads back:",
                commits(shown.loose.count)
            ));
            list(&mut text, &shown.loose, plain);
            text.push("To keep them, go back and type a name for a new branch.".into());
            text.push(String::new());
        }
        if !same {
            text.extend(self.company(&root));
        }
        if !same && !shown.changed.is_empty() {
            let count = files(shown.changed.len());
            text.push(format!(
                "{count} with changes come along. Git refuses when {name} has another version of one."
            ));
            let names = shown.changed.iter().take(100);
            text.extend(names.map(|p| format!("  {}", clean(&p.to_string_lossy()))));
        }
        let task = Task::Switch(start);
        if text.is_empty() {
            return self.start_shown(&root, task, shown);
        }
        let title = clean(&format!("Switch this worktree to {name}?"));
        let choices = vec![('s', "Switch")];
        self.overlay
            .open(Ask::new(title, "", text, choices, move |app, choice| {
                if choice.is_some() {
                    app.start_shown(&root, task, shown)?;
                }
                Ok(true)
            }));
        Ok(())
    }

    /// Where a new branch starts.
    pub(super) fn ask_start(&mut self, root: PathBuf, shown: Arc<Snapshot>, name: String) {
        use branch::task::Start;
        let mut text = vec![];
        let mut choices = vec![];
        let mut starts = vec![];
        if let Some(head) = &shown.head {
            let own = shown.branch.clone().unwrap_or(head[..8].to_owned());
            text.push(format!(
                "h  At the current commit of {own}. Your changes stay."
            ));
            choices.push(('h', "Here"));
            starts.push((
                head.clone(),
                shown.branch.as_ref().map(|b| format!("refs/heads/{b}")),
            ));
        }
        if let Some(base) = shown
            .base
            .as_ref()
            .filter(|b| Some(&b.tip) != shown.head.as_ref())
        {
            text.push(format!(
                "b  At {}, as of the last fetch.",
                short(&base.full)
            ));
            choices.push(('b', "Base"));
            starts.push((base.tip.clone(), Some(base.full.clone())));
        }
        let title = clean(&format!("Where does {name} start?"));
        let text = text.iter().map(|l| clean(l)).collect();
        self.overlay
            .open(Ask::new(title, "", text, choices, move |app, choice| {
                if let Some((at, from)) = choice.and_then(|i| starts.get(i)).cloned() {
                    app.ask_switch(root, shown, Start::New { name, at, from })?;
                }
                Ok(true)
            }));
    }
}
