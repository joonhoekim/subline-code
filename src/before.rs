//! The sessions that were open when their daemon ended, by a reboot or
//! otherwise. slc notes what is open while it runs. The list is offered later
//! and nothing in it starts by itself. A session that the user closed ended
//! under a daemon that went on, so it is not in the list.
pub mod dialog;
pub mod job;
mod store;

use crate::{
    agents::{
        catalog::Agent,
        launcher,
        options::{Launch, NEVER},
        resume,
    },
    layout_store::Place,
    project_settings::Stores,
    projects::Tree,
    sessions::{self, Session, Start},
    settings::{Kind, Setting},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub use store::{claim, dismiss, forget_screens, once, put_back, reopened, screen};

pub const SCREENS: Setting = Setting {
    key: "keep_last_screens",
    name: "Keep last screens",
    description: "Save the last 200 rows of each session in a private file, to read after a reboot. They can hold secrets shown there. Turning this off deletes them.",
    kind: Kind::Switch,
    default: 0,
};

const OPEN: &str = "This conversation is open already";

/// Which session it was. A new daemon counts from one again.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub daemon: String,
    pub id: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub key: Key,
    pub identity: Option<String>,
    pub name: String,
    pub project: PathBuf,
    pub root: PathBuf,
    /// Where it was working. None when nothing reported it.
    pub dir: Option<PathBuf>,
    /// The program of the agent in front, if any.
    pub agent: Option<String>,
    /// The number of its conversation.
    pub conversation: Option<String>,
    /// Seconds since the epoch.
    pub seen: u64,
    /// When it was no longer listed. A shutdown ends the sessions shortly
    /// before the daemon, so it is kept for a moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<u64>,
}

/// The warning comes first, because a long command is cut.
fn warned(skips: bool, note: String) -> String {
    match skips {
        true => format!("{NEVER} · {note}"),
        false => note,
    }
}

impl Entry {
    pub fn of(session: &Session, tree: &Tree, daemon: &str, now: u64) -> Self {
        let conversation = session
            .agents
            .first()
            .filter(|_| session.agent_program.is_some())
            .and_then(|a| resume::conversation(a.resume.as_deref(), a.transcript.as_deref()));
        let agent = conversation.as_ref().map(|c| c.program.clone());
        Self {
            key: Key {
                daemon: daemon.into(),
                id: session.id,
            },
            identity: session.identity.clone(),
            name: session.name.clone(),
            project: tree.project.clone(),
            root: tree.root.clone(),
            dir: session.dir.clone(),
            agent: agent.or_else(|| session.agent_program.clone()),
            conversation: conversation.map(|c| c.id),
            seen: now,
            gone: None,
        }
    }

    fn folder(&self) -> &Path {
        self.dir.as_deref().unwrap_or(&self.root)
    }

    fn wanted(&self) -> Option<resume::Conversation> {
        Some(resume::Conversation {
            program: self.agent.clone()?,
            id: self.conversation.clone()?,
        })
    }

    /// What opening it runs, or why it cannot open. Looks at the disk.
    pub fn plan(
        &self,
        agents: &[Agent],
        running: &[Session],
        stores: &Stores,
    ) -> Result<Plan, String> {
        let folder = self.folder();
        if !folder.is_dir() {
            return Err(format!("Folder is gone: {}", folder.display()));
        }
        let Some(program) = &self.agent else {
            return Ok(Plan {
                launch: Launch {
                    command: vec![],
                    vars: vec![],
                },
                note: "a shell".into(),
            });
        };
        let settings = stores.load(&self.project);
        settings.readable()?;
        let (agent, launch, note) = if let Some(wanted) = self.wanted() {
            // Two agents on one conversation would overwrite each other.
            if resume::alive(running, &wanted).is_some() {
                return Err(OPEN.into());
            }
            let (agent, command) = resume::command(agents, &wanted)?;
            let options = settings.agent(&agent.id);
            let launch = options.resume(agent, command)?;
            let note = launcher::shown(&launch.command);
            (agent, launch, warned(options.resume_skips(agent), note))
        } else {
            let agent = resume::agent(agents, program)
                .ok_or_else(|| format!("No agent named {program} in slc agent list"))?;
            let options = settings.agent(&agent.id);
            let launch = options.launch(agent, "")?;
            let shown = launcher::shown(&launch.command);
            let note = format!("{shown} (a new conversation)");
            (agent, launch, warned(options.skips(agent), note))
        };
        if !agent.installed() {
            return Err(agent.missing());
        }
        Ok(Plan { launch, note })
    }

    /// Start it again under its old name. Its number is a new one.
    pub fn open(&self, agents: &[Agent], running: &[Session]) -> Result<u64, String> {
        let stores = Stores::user();
        let launch = self.plan(agents, running, &stores)?.launch;
        let mut vars = stores.load(&self.project).environment();
        vars.extend(launch.vars);
        let start = Start {
            name: Some(self.name.clone()).filter(|n| !n.is_empty()),
            command: launch.command,
            vars: &vars,
        };
        let start = || sessions::start(self.folder(), start).map_err(|e| e.to_string());
        if self.conversation.is_none() {
            return start();
        }
        match once(self, running, start)? {
            Once::Started(id) => Ok(id),
            Once::Runs(_) => Err(OPEN.into()),
        }
    }
}

/// What became of a conversation that was to start.
#[derive(Debug, PartialEq)]
pub enum Once {
    Started(u64),
    /// It is open in this session.
    Runs(u64),
}

#[derive(Debug)]
pub struct Plan {
    launch: Launch,
    /// The command for the user to read.
    pub note: String,
}

/// What a window knows about the sessions from before.
#[derive(Default)]
pub struct Before {
    pub entries: Vec<Entry>,
    pub spots: Vec<Spot>,
    /// The places this window has noted. It writes them again only when they
    /// change, because another window can have its own.
    pub noted: HashMap<PathBuf, Place>,
}

/// Where the tabs of a worktree were under one daemon.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    pub daemon: String,
    pub root: PathBuf,
    pub place: Place,
}

impl Before {
    pub fn of(&self, root: &Path) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.root == root)
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests;
