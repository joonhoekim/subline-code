//! A worktree for an issue or a pull request: its name, its commit and the
//! link back. What exists already is offered instead of made twice.
use super::links;
use crate::{
    Action, App, add, create,
    overlay::{Flow, Overlay},
    projects::{self, Tree},
    sessions::clean,
    ui::{self, Layout},
    widgets::Confirm,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};
use subline_forge::{Change, Client, Item, Kind, Link, Local, Programs, Reference, local, remote};

/// Where a new worktree comes from. Kept in the request for it.
#[derive(Clone, Debug)]
pub struct Origin {
    pub link: Link,
    pull: Option<Change>,
    /// The name in the remote and the one the service uses since a change.
    renamed: Option<(String, String)>,
    /// The commits are from a repository that is none of the remotes.
    pub foreign: bool,
}

#[derive(Debug)]
pub struct Plan {
    pub origin: Origin,
    pub branch: String,
    /// The branch exists, so it is checked out as it is.
    pub existing: bool,
    /// A worktree that already has it.
    pub open: Option<PathBuf>,
}

/// `12-fix-the-crash`. Letters of every script stay.
fn slug(number: u64, title: &str) -> String {
    let mut name = number.to_string();
    let lower = title.to_lowercase();
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        if name.chars().count() + word.chars().count() >= 48 {
            break;
        }
        name.push('-');
        name.push_str(word);
    }
    if name.contains('-') {
        name
    } else {
        format!("issue-{number}")
    }
}

fn has_branch(root: &Path, branch: &str) -> bool {
    let name = format!("refs/heads/{branch}");
    local::read(root, &["show-ref", "--verify", "--quiet", &name]).is_ok()
}

/// Look up `reference` and decide what to create. Changes nothing.
pub fn plan(source: &Tree, reference: &Reference) -> Result<Plan, String> {
    let root = &source.root;
    let mut local = Local::read(root).map_err(|e| e.to_string())?;
    let mut client = local
        .client(&Programs::default())
        .and_then(Client::settle)
        .map_err(|e| e.to_string())?;
    if let Reference::Address(link) = reference {
        let Some(repo) = &link.repo else {
            return Err("Use the address of an issue or a pull request".into());
        };
        // An issue can live in another repository. Commits have to be ours.
        client.repo.kind = repo.kind;
        client.repo.host.clone_from(&repo.host);
    }
    let found = client.item(reference).map_err(|e| e.to_string())?;
    let (link, title, pull) = match found {
        Item::Issue(issue) => (link_to(&issue.url)?, issue.title, None),
        Item::Pull(change) => (link_to(&change.url)?, change.title.clone(), Some(*change)),
    };
    // The service answers to an old name and tells the new one.
    let asked = match reference {
        Reference::Address(Link { repo: Some(r), .. }) => &r.path,
        _ => &client.repo.path,
    };
    let renamed = pull
        .as_ref()
        .filter(|change| !change.repo.eq_ignore_ascii_case(asked))
        .map(|change| (asked.clone(), change.repo.clone()));
    if let Some((old, new)) = &renamed {
        local.rename(&client.repo.host, old, new);
    }
    let ours = local.repositories(&client.repo.host);
    let foreign = pull.as_ref().is_some_and(|change| {
        let source = change.source.as_ref();
        source.is_none_or(|s| !ours.contains(&s.to_lowercase()))
    });
    let origin = Origin {
        link,
        pull,
        renamed,
        foreign,
    };
    // Read now, because another window can have made one since.
    let trees = projects::direct(std::slice::from_ref(&source.project));
    let linked = trees.iter().find(|tree| {
        let links = links::read(&tree.root).unwrap_or_default();
        links.iter().any(|l| l.same(&origin.link))
    });
    let (branch, existing) = match &origin.pull {
        None => {
            let name = slug(origin.link.number.unwrap_or(0), &title);
            let exists = has_branch(root, &name);
            (name, exists)
        }
        Some(change) => {
            if !ours.contains(&change.repo.to_lowercase())
                && !client.repo.path.eq_ignore_ascii_case(&change.repo)
            {
                return Err(format!(
                    "This pull request belongs to {}, and this checkout to {}",
                    change.repo, client.repo.path
                ));
            }
            branch_for(root, &local, foreign, change)
        }
    };
    let open = linked.or_else(|| {
        let mut trees = trees.iter();
        trees.find(|t| existing && t.git && t.branch == branch)
    });
    Ok(Plan {
        open: open.map(|tree| tree.root.clone()),
        origin,
        branch,
        existing,
    })
}

fn link_to(url: &str) -> Result<Link, String> {
    Link::parse(url).map_err(|e| format!("The service sent an unusable address. {e}"))
}

/// The local name for the branch of a pull request, and whether it exists. A
/// local branch of the same name can be about something else.
fn branch_for(root: &Path, local: &Local, foreign: bool, change: &Change) -> (String, bool) {
    let is_this = |name: &str| match local.head(name) {
        local::Head::Number(number) => number == change.number,
        local::Head::Branch(head) => {
            let commit = local::read(root, &["rev-parse", &format!("refs/heads/{name}")]);
            commit.is_ok_and(|c| c == change.head) || !foreign && head == change.branch
        }
    };
    let owner = change.source.as_deref().and_then(|s| s.split('/').next());
    let owner = owner.unwrap_or("fork");
    // A fork's main is not the main of this repository, and its origin/main
    // would stand for ours in every later command.
    let shadows = |name: &str| {
        name == change.base
            || local.remotes.iter().any(|r| {
                let theirs = format!("refs/remotes/{}/{name}", r.name);
                name.starts_with(&format!("{}/", r.name))
                    || local::read(root, &["show-ref", "--verify", "--quiet", &theirs]).is_ok()
            })
    };
    // Git has these names, but refuses or misreads them for a local branch.
    let odd =
        |name: &str| name.starts_with(['-', '@']) || name == "HEAD" || name.starts_with("refs/");
    let own = if odd(&change.branch) || foreign && shadows(&change.branch) {
        String::new()
    } else {
        change.branch.clone()
    };
    let numbered = format!("pr-{}-{}", change.number, change.branch);
    let names = [own, format!("{owner}-{}", change.branch), numbered];
    let mut names = names.into_iter().filter(|n| !n.is_empty());
    let known = names.clone().find(|n| has_branch(root, n) && is_this(n));
    if let Some(name) = known {
        return (name, true);
    }
    // When all three are taken, creation names the one in the way.
    let last = names.clone().next_back().unwrap_or_default();
    let free = names.find(|name| !has_branch(root, name));
    (free.unwrap_or(last), false)
}

impl Origin {
    /// What the form shows as the starting point.
    pub fn from(&self) -> Option<String> {
        let change = self.pull.as_ref()?;
        let kind = self.link.repo.as_ref()?.kind;
        Some(format!("{} {}{}", kind.pull(), kind.sign(), change.number))
    }

    /// Create the worktree that `request` describes and store the link. The
    /// notes say what is missing from it.
    pub fn create(
        &self,
        request: &add::Request,
        base: Option<&str>,
        target: &Path,
    ) -> Result<(PathBuf, Vec<String>), String> {
        let root = &request.source.root;
        let starts_here = self.from().is_some_and(|from| request.base == *from);
        let (path, mut notes) = match &self.pull {
            Some(change) if !request.existing && starts_here => {
                let kind = self.link.repo.as_ref().map_or(Kind::GitHub, |r| r.kind);
                self.check_out(root, kind, change, &request.branch, target)?
            }
            _ => (create::create(root, &request.branch, base, target)?, vec![]),
        };
        if let Err(e) = links::add(&path, self.link.clone()) {
            notes.push(format!("Link not stored · {e}"));
        }
        Ok((path, notes))
    }

    fn check_out(
        &self,
        root: &Path,
        kind: Kind,
        change: &Change,
        branch: &str,
        target: &Path,
    ) -> Result<(PathBuf, Vec<String>), String> {
        if change.head.is_empty() || !change.head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("The service did not name the commit".into());
        }
        if has_branch(root, branch) {
            return Err(format!("A branch named {branch} already exists"));
        }
        let mut local = Local::read(root).map_err(|e| e.to_string())?;
        let host = self.link.repo.as_ref().map_or("", |r| &r.host);
        if let Some((old, new)) = &self.renamed {
            local.rename(host, old, new);
        }
        // Reach every repository the way the user reaches one of them.
        let base = local.remote_of(host, &change.repo);
        let any = || {
            let mut remotes = local.remotes.iter();
            remotes.find(|r| r.address.as_ref().is_some_and(|a| a.host == host))
        };
        let near = base
            .or_else(any)
            .ok_or("No remote reaches this repository")?;
        // As written there, which can be an old name.
        let near_path = remote::Address::parse(&near.url).map_or(String::new(), |a| a.path);
        let url_of = |path: &str| {
            remote::sibling(&near.url, &near_path, path)
                .ok_or_else(|| format!("Cannot tell how to reach {path}"))
        };
        let from = match base {
            Some(remote) => remote.name.clone(),
            None => url_of(&change.repo)?,
        };
        let number = change.number;
        let pull = match kind {
            Kind::GitHub => format!("refs/pull/{number}/head"),
            Kind::GitLab => format!("refs/merge-requests/{number}/head"),
        };
        local::fetch(root, &from, &[&pull])
            .map_err(|e| format!("Cannot fetch {}{number} · {e}", kind.sign()))?;
        let commit = format!("{}^{{commit}}", change.head);
        local::read(root, &["cat-file", "-e", &commit])
            .map_err(|_| "The pull request changed while it was fetched. Try again")?;

        // Where a push should go: the branch itself when that is allowed,
        // or only updates from the pull request.
        let source = change.source.as_deref();
        let source_remote = source.and_then(|s| local.remote_of(host, s));
        let head = format!("refs/heads/{}", change.branch);
        let (remote, merge, push) = match (source_remote, source) {
            (Some(remote), _) => {
                // Without this the branch has nothing to compare with. A
                // merged request may have no branch any more.
                let track = format!("+{head}:refs/remotes/{}/{}", remote.name, change.branch);
                let _ = local::fetch(root, &remote.name, &[&track]);
                (remote.name.clone(), head, false)
            }
            (None, Some(source)) if change.editable => (url_of(source)?, head, true),
            _ => (from, pull, false),
        };
        let path = create::create(root, branch, Some(&change.head), target)?;
        let mut settings = vec![("remote", &remote), ("merge", &merge)];
        if push {
            settings.push(("pushRemote", &remote));
        }
        let mut notes = vec![];
        for (key, value) in settings {
            let key = format!("branch.{branch}.{key}");
            if let Err(e) = local::read(root, &["config", &key, value]) {
                notes.push(format!("{key} not set · {e}"));
            }
        }
        Ok((path, notes))
    }
}

/// Finds out what a reference stands for while the window goes on, then opens
/// the form with everything filled in.
pub struct Prepare {
    /// Taken when the form opens again.
    form: Option<add::Form>,
    /// The user was in the form before, so backing out returns to it.
    back: bool,
    name: String,
    error: Option<String>,
    job: mpsc::Receiver<Result<Plan, String>>,
}

impl Prepare {
    pub fn new(form: add::Form, back: bool, reference: Reference) -> Self {
        let name = match &reference {
            Reference::Number(n) => format!("#{n}"),
            Reference::Pull(n) => format!("!{n}"),
            Reference::Address(link) => link.label(),
        };
        let (send, job) = mpsc::channel();
        let tree = form.request.source.clone();
        thread::spawn(move || {
            let _ = send.send(plan(&tree, &reference));
        });
        Self {
            form: Some(form),
            back,
            name,
            error: None,
            job,
        }
    }
}

impl Overlay for Prepare {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let title = format!("New worktree for {}", self.name);
        ui::prompt::notice(
            f,
            layout,
            &title,
            "Asking the service…",
            self.error.as_deref(),
        );
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let close = match event {
            Event::Key(k) => {
                k.code == Key::Esc
                    || k.code == Key::Enter && self.error.is_some()
                    || k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL)
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into()) == Some(Action::Cancel)
            }
            _ => false,
        };
        Ok(match self.form.take_if(|_| close) {
            Some(form) if self.back => Flow::then(move |app| {
                app.overlay.open(form);
                Ok(true)
            }),
            _ if close => Flow::Close,
            _ => Flow::Stay,
        })
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if self.error.is_some() {
            return None;
        }
        let answer = match self.job.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("The lookup stopped. Try again".into()),
            Ok(answer) => answer,
        };
        match answer {
            Ok(plan) => {
                let form = self.form.take()?;
                Some(Flow::then(move |app| {
                    offer(app, form, plan);
                    Ok(true)
                }))
            }
            Err(error) => {
                self.error = Some(clean(&error.replace('\n', " ")));
                Some(Flow::Stay)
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

fn offer(app: &mut App, mut form: add::Form, plan: Plan) {
    let Some(path) = plan.open.clone() else {
        plan.fill(&mut form.request);
        app.overlay.open(form);
        return;
    };
    // The form can start the chosen agent in a worktree that has a branch.
    if form.agent.is_some()
        && let Some(w) = app.trees.iter().find(|w| w.tree.root == path)
    {
        form.request.branch = w.tree.branch.as_str().into();
        form.request.existing = true;
        app.overlay.open(form);
        return;
    }
    app.overlay.open(Confirm {
        title: "Open the worktree that exists?".into(),
        note: format!("{} already has one.", plan.origin.link.label()),
        items: vec![path.to_string_lossy().into_owned()],
        button: "Open",
        run: Box::new(move |_| {
            let path = path.clone();
            Ok(Flow::then(|app| app.reveal(path).map(|()| true)))
        }),
    });
}

impl Plan {
    pub fn fill(self, request: &mut add::Request) {
        request.branch = self.branch.as_str().into();
        request.existing = self.existing;
        request.base = self.origin.from().unwrap_or_default().as_str().into();
        request.origin = Some(self.origin);
    }
}

/// Whether a branch field holds a reference instead of a name.
pub fn reference(text: &str) -> Option<Reference> {
    let marked = text.starts_with(['#', '!']) || text.contains("://");
    marked.then(|| Reference::parse(text).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_settings::Stores;

    #[test]
    fn names_are_short_readable_and_valid_for_any_title() {
        for (title, name) in [
            ("Fix: the crash (again)!", "12-fix-the-crash-again"),
            ("창 크기 조절 오류", "12-창-크기-조절-오류"),
            ("../..//@{-1}~^:", "12-1"),
            ("???", "issue-12"),
            (
                "A very long title that goes on and on until nobody reads it",
                "12-a-very-long-title-that-goes-on-and-on-until",
            ),
        ] {
            assert_eq!(slug(12, title), name);
        }
    }

    #[test]
    fn the_form_opens_filled_in_and_an_existing_worktree_is_offered() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![temp.path().into()]).unwrap();
        let source = app.current().tree.clone();
        let link = Link::parse("https://github.com/o/r/issues/12").unwrap();
        let plan = |open| Plan {
            origin: Origin {
                link: link.clone(),
                pull: None,
                renamed: None,
                foreign: false,
            },
            branch: "12-crash".into(),
            existing: false,
            open,
        };
        let form = || add::Form::new(source.clone(), Stores::at(temp.path()));
        offer(&mut app, form(), plan(None));
        let request = &app.overlay.get::<add::Form>().unwrap().request;
        assert_eq!(&*request.branch, "12-crash");
        assert!(request.origin.is_some() && request.base.is_empty());
        offer(&mut app, form(), plan(Some("/elsewhere".into())));
        let question = app.overlay.get::<Confirm>().unwrap();
        assert_eq!(question.items, ["/elsewhere"]);
        // An agent and its task survive the lookup.
        let mut busy = form();
        busy.agents = vec![crate::testing::agent_named("claude")];
        busy.agent = Some(0);
        busy.prompt = "fix it".into();
        let root = app.current().tree.root.clone();
        offer(&mut app, busy, plan(Some(root)));
        let form = app.overlay.get::<add::Form>().unwrap();
        assert_eq!((form.agent, &*form.prompt), (Some(0), "fix it"));
        assert!(form.request.existing);
    }

    #[test]
    fn only_marked_text_in_a_branch_field_is_a_reference() {
        assert_eq!(reference("#12"), Some(Reference::Number(12)));
        assert_eq!(reference("!3"), Some(Reference::Pull(3)));
        assert!(reference("https://github.com/o/r/pull/7").is_some());
        for name in ["12", "fix/12", "#fix", "12-fix"] {
            assert_eq!(reference(name), None, "{name}");
        }
    }
}
