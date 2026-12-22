//! Starting an agent or a shell, and what the window remembers of it.
use super::*;

use crate::{
    agents::{
        catalog::{self, Agent},
        launcher::Launcher,
        resume,
    },
    background::{Job, Pace},
    project_settings::Stores,
    sync,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AgentAction {
    /// Choose a shell or an agent for the current pane.
    Launch,
    /// The same for the pane of a tab.
    LaunchIn(usize),
    /// Continue the conversation of a tab, or go to where it runs.
    Resume(usize),
    /// The same for a row of the Agents list.
    ResumeRow(usize),
}

pub const LAUNCH: Command = Command {
    id: "agents.launch",
    name: "New session",
    place: Place::Window,
    bindings: &[char('n')],
    help: HelpRow::Row(
        &["agents.launch", "sessions.new", "worktrees.refresh"],
        "New agent or shell / shell / refresh",
    ),
    action: |_| Some(Action::Agents(AgentAction::Launch)),
    available: |_| true,
};

pub const RESUME: Command = Command {
    id: "agents.resume",
    name: "Resume conversation",
    place: Place::Conversation,
    bindings: &[char('O')],
    help: HelpRow::Own,
    action: |app| {
        let index = app.current().active?;
        matches!(app.current().page(), Some(Page::Conversation(_)))
            .then_some(Action::Agents(AgentAction::Resume(index)))
    },
    available: |app| matches!(app.current().page(), Some(Page::Conversation(_))),
};

/// A program that ends this soon most likely refused to start.
const EARLY: Duration = Duration::from_secs(10);

/// Programs started from here. Their tabs close when they end, so a program
/// that fails at once would leave no trace of the reason.
#[derive(Default)]
pub struct Launches {
    next: String,
    started: Vec<(u64, String, Instant)>,
    unasked: Option<Unasked>,
}

/// The agents of a project that continue without asking permission.
#[derive(PartialEq)]
pub struct Unasked {
    project: PathBuf,
    agents: Vec<Agent>,
    /// Their ids.
    skipping: Vec<String>,
}

impl Unasked {
    fn of(project: PathBuf, agents: Vec<Agent>, stores: &Stores) -> Self {
        let settings = stores.load(&project);
        let skips = |a: &&Agent| settings.agent(&a.id).resume_skips(a);
        Self {
            skipping: agents.iter().filter(skips).map(|a| a.id.clone()).collect(),
            project,
            agents,
        }
    }
}

/// Reads them while something on screen can resume a conversation.
pub struct ModeJob(PathBuf);

impl Job for ModeJob {
    type Reply = Unasked;
    const PACE: Pace = Pace {
        least: Duration::from_secs(2),
        most: Duration::from_secs(10),
    };

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let past = |page: &Page| matches!(page, Page::Conversation(_));
        let open = sync::panes(app).any(|(_, page)| past(page));
        let listed = || (0..w.agent_count()).any(|i| w.agent_page(i).as_ref().is_some_and(past));
        (open || w.panel == Panel::Agents && listed()).then(|| Self(w.tree.project.clone()))
    }

    /// The button is there and does not say how the agent starts yet.
    fn urgent(app: &App) -> bool {
        let known = app.launches.unasked.as_ref().map(|u| &u.project);
        app.trees
            .get(app.selected)
            .is_some_and(|w| known != Some(&w.tree.project))
    }

    fn read(self) -> Unasked {
        Unasked::of(self.0, catalog::all().0, &Stores::user())
    }

    fn apply(reply: Unasked, app: &mut App) -> bool {
        let changed = app.launches.unasked.as_ref() != Some(&reply);
        app.launches.unasked = Some(reply);
        changed
    }
}

impl Launches {
    pub fn started(&mut self, id: u64) {
        self.started.retain(|(_, _, at)| at.elapsed() < EARLY);
        let command = std::mem::take(&mut self.next);
        if !command.is_empty() {
            self.started.push((id, command, Instant::now()));
        }
    }

    /// What to say when one of the sessions that ended had just started.
    pub fn ended(&mut self, ended: &HashSet<u64>) -> Option<String> {
        let index = self.started.iter().position(|s| ended.contains(&s.0))?;
        let (_, command, at) = self.started.remove(index);
        (at.elapsed() < EARLY)
            .then(|| format!("Ended at once. Run it in a shell to see why: {command}"))
    }
}

impl AgentAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Launch)
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Launch => {
                if app.starting.is_none() && app.pending.is_none() {
                    let launcher = Launcher::open(&app.current().tree);
                    app.overlay.open(launcher);
                }
            }
            Self::LaunchIn(i) => {
                app.remember();
                app.current_mut().select(i);
                app.focus_right = false;
                app.load()?;
                Self::Launch.run(app)?;
            }
            Self::Resume(i) => {
                let page = app.current().tabs.get(i).map(|t| t.page.clone());
                app.resume(page)?;
            }
            Self::ResumeRow(i) => {
                let page = app.current().agent_page(i);
                app.resume(page)?;
            }
        }
        Ok(())
    }
}

impl App {
    /// Whether the conversation goes on with an agent that asks nothing.
    pub fn resumes_unasked(&self, record: &workspace::Record) -> bool {
        let project = &self.current().tree.project;
        let known = self.launches.unasked.as_ref();
        let known = known.filter(|u| u.project == *project);
        known.zip(record.conversation()).is_some_and(|(u, wanted)| {
            resume::agent(&u.agents, &wanted.program).is_some_and(|a| u.skipping.contains(&a.id))
        })
    }

    fn resume(&mut self, page: Option<Page>) -> Result<(), String> {
        let Some(Page::Conversation(record)) = page else {
            return Ok(());
        };
        let wanted = record
            .conversation()
            .ok_or("The report does not say which conversation this was")?;
        if let Some(id) = resume::alive(&self.reports, &wanted) {
            // The row of a session can be hidden below its lead.
            if !self.trees.iter().any(|w| w.session(id).is_some()) {
                return Err(format!("It runs in session #{id}, outside this workspace"));
            }
            return SessionAction::Open(id).run(self);
        }
        let tree = self.current().tree.clone();
        let shown = format!("{} {}", wanted.program, wanted.id);
        let rows = self.reports.clone();
        let told = self.resumes_unasked(&record);
        self.start_session(shown, move || resume::start(&record, &tree, &rows, told));
        Ok(())
    }

    /// Start a session away from the input thread. It opens as a tab of the
    /// current pane once the daemon lists it. `command` is what to tell the
    /// user when it ends at once. Leave it empty for a shell.
    pub fn start_session(
        &mut self,
        command: String,
        start: impl FnOnce() -> Result<u64, String> + Send + 'static,
    ) {
        if self.starting.is_some() || self.pending.is_some() {
            return;
        }
        self.error = None;
        if self.attached {
            self.detach();
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(start());
        });
        self.launches.next = command;
        self.starting = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{project_settings::Place, testing::*};

    #[test]
    fn a_button_that_resumes_says_when_the_agent_will_ask_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![dir.path().into()]).unwrap();
        let record = workspace::Record {
            session: "earlier".into(),
            transcript: None,
            resume: Some("claude --resume a1".into()),
            cwd: None,
            at: 0,
        };
        app.current_mut().open(Page::Conversation(record.clone()));
        let project = app.current().tree.project.clone();
        let agents = vec![agent_named("claude"), agent_named("codex")];
        let stores = Stores::at(dir.path());
        let look = |app: &mut App, agent: &str| {
            let skip = |o: &mut crate::agents::options::Options| {
                o.set("permissions", Some(vec!["skip".into()]))
            };
            stores
                .change_agent(&project, Place::Everywhere, agent, skip)
                .unwrap();
            let reply = Unasked::of(project.clone(), agents.clone(), &stores);
            ModeJob::apply(reply, app)
        };
        assert!(look(&mut app, "codex"));
        assert!(!app.resumes_unasked(&record), "that is another agent");
        assert!(!screen(&mut app, 100, 24).join("\n").contains("NEVER"));
        assert!(look(&mut app, "claude"));
        assert!(!look(&mut app, "claude"), "nothing new to draw");
        let wide = screen(&mut app, 100, 24).join("\n");
        assert!(wide.contains("Resume · NEVER ASKS PERMISSION"), "{wide}");
        let small = screen(&mut app, 44, 10).join("\n");
        assert!(small.contains("NEVER ASKS"), "{small}");
        // It is of this project only.
        app.launches.unasked.as_mut().unwrap().project = "/other".into();
        assert!(!app.resumes_unasked(&record) && ModeJob::urgent(&app));
    }
}
