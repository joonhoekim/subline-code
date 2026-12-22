//! Starting an agent or a shell, and what the window remembers of it.
use super::*;

use crate::agents::launcher::Launcher;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AgentAction {
    /// Choose a shell or an agent for the current pane.
    Launch,
    /// The same for the pane of a tab.
    LaunchIn(usize),
}

pub const LAUNCH: Command = Command {
    name: "New session",
    key: "n",
    bindings: &[char('n')],
    help: HelpRow::Group(|app| {
        if (tools::FIRST.available)(app) {
            (
                "n / N / r / b",
                "New agent or shell / shell / refresh / tool",
            )
        } else {
            ("n / N / r", "New agent or shell / shell / refresh")
        }
    }),
    action: |_| Some(Action::Agents(AgentAction::Launch)),
    available: |_| true,
};

/// A program that ends this soon most likely refused to start.
const EARLY: Duration = Duration::from_secs(10);

/// Programs started from here. Their tabs close when they end, so a program
/// that fails at once would leave no trace of the reason.
#[derive(Default)]
pub struct Launches {
    next: String,
    started: Vec<(u64, String, Instant)>,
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
        }
        Ok(())
    }
}

impl App {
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
