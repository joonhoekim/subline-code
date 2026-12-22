//! What may be started from a phone: the agents the user allowed in a project,
//! for the Telegram bot and the page of `subline-terminal serve` alike.
use crate::{
    add::{Program, Request},
    agents::{
        catalog::{self, Agent},
        launcher, options,
    },
    decisions::body,
    include::Progress,
    project_settings::Stores,
    projects,
    sessions::{self, clean},
    state_file::{Directory, StateFile},
};
use anyhow::{Context, Error, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, path::PathBuf, sync::Arc};

const FILE: StateFile = StateFile {
    name: "phone-projects.json",
    label: "Phone projects",
    limit: 256 * 1024,
};
/// The longest instruction, in characters.
const INSTRUCTION: usize = 8000;

pub const NO_DAEMON: &str = "no session service runs on the computer";

/// Where an agent may be started, and which.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub root: PathBuf,
    pub agent: String,
}

pub struct Begun {
    pub session: u64,
    /// What was left out, for the user to know.
    pub notes: Vec<String>,
}

pub fn projects(dir: &Path) -> Result<Vec<Project>> {
    match FILE.read(dir)? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .context("phone-projects.json in the state directory is damaged"),
        None => Ok(vec![]),
    }
}

fn change(dir: &Path, change: impl FnOnce(&mut Vec<Project>) -> Result<()>) -> Result<()> {
    let dir = Directory::private(dir)?.lock()?;
    let mut all = projects(dir.path())?;
    change(&mut all)?;
    Ok(FILE.write(&dir, &serde_json::to_vec(&all)?)?)
}

/// Allow `agent` in `folder`, beside others there. Without a name it is the
/// first installed one that takes an instruction.
pub fn allow(dir: &Path, folder: &str, agent: Option<&str>) -> Result<Project> {
    let root = Path::new(folder)
        .canonicalize()
        .with_context(|| folder.to_owned())?;
    ensure!(root.is_dir(), "expected a folder");
    ensure!(root.to_str().is_some(), "expected a path in UTF-8");
    let agent = match agent {
        Some(name) => name.to_owned(),
        None => {
            let mut installed = catalog::catalog().into_iter();
            let first = installed.find(|a| a.prompt != catalog::Prompt::None);
            first
                .context("no agent that takes an instruction is installed")?
                .id
        }
    };
    // The phone always sends an instruction, and not every agent takes one.
    let found = catalog::find(&agent).map_err(Error::msg)?;
    found.start("x").map_err(Error::msg)?;
    options::asks(&found).map_err(Error::msg)?;
    let project = Project { root, agent };
    change(dir, |all| {
        if !all.contains(&project) {
            all.push(project.clone());
        }
        Ok(())
    })?;
    Ok(project)
}

/// Take back one agent of a folder, or all. The folder may be gone, or a link
/// to another one by now.
pub fn forbid(dir: &Path, folder: &str, agent: Option<&str>) -> Result<PathBuf> {
    let named = std::path::absolute(folder)?;
    let real = named.canonicalize().unwrap_or_else(|_| named.clone());
    let mut path = real.clone();
    change(dir, |all| {
        let count = all.len();
        if !all.iter().any(|p| p.root == real) {
            path = named;
        }
        all.retain(|p| p.root != path || agent.is_some_and(|a| a != p.agent));
        ensure!(all.len() < count, "that is not in the list");
        Ok(())
    })?;
    Ok(path)
}

/// The text of an instruction as an agent gets it, with its lines.
pub fn instruction(text: &str) -> Result<String> {
    let lines: Vec<_> = text
        .lines()
        .map(|l| clean(&l.replace('\t', "    ")))
        .collect();
    let text = lines.join("\n");
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || body::hidden(c));
    let text = text.trim_end();
    ensure!(!text.is_empty(), "write what the agent should do");
    no_command(text)?;
    ensure!(
        text.chars().count() <= INSTRUCTION,
        "use up to {INSTRUCTION} characters"
    );
    Ok(text.into())
}

/// Agents run such a line in a shell, without asking for a permission.
pub fn no_command(text: &str) -> Result<()> {
    ensure!(
        !text.starts_with(['!', '！']),
        "a line that starts with ! would run as a command"
    );
    Ok(())
}

impl Project {
    /// Stays the same while it names the same agent in the same folder, so
    /// that a phone with an old list cannot start something else.
    pub fn id(&self) -> String {
        let root = self.root.as_os_str().as_encoded_bytes();
        let both = [root, b"\0", self.agent.as_bytes()].concat();
        subline_core::fingerprint(&both).chars().take(32).collect()
    }

    fn ready(&self) -> Result<Agent> {
        ensure!(self.root.is_dir(), "the folder is gone");
        // It was allowed as a path without links. One put there since then
        // would start the agent in a folder that nobody allowed.
        let real = self.root.canonicalize()?;
        ensure!(real == self.root, "the folder leads elsewhere now");
        // A daemon started from here would end with what serves the phone.
        sessions::connect().context(NO_DAEMON)?;
        let agent = catalog::find(&self.agent).map_err(Error::msg)?;
        ensure!(agent.installed(), "{}", agent.missing());
        Ok(agent)
    }

    /// Start the agent in the folder as it is.
    pub fn start(&self, text: &str) -> Result<Begun> {
        let agent = self.ready()?;
        let trees = projects::direct(std::slice::from_ref(&self.root));
        let tree = trees.iter().find(|t| t.root == self.root);
        let main = tree.map_or(&self.root, |t| &t.project);
        let settings = Stores::user().load(main);
        let launch = options::launch_asking(&self.agent, text, &settings).map_err(Error::msg)?;
        let session = launcher::start(&agent, main, &self.root, launch).map_err(Error::msg)?;
        Ok(Begun {
            session,
            notes: vec![],
        })
    }

    /// Start the agent in a worktree of its own on a new branch. What the
    /// repository wants to run and the user did not approve is left out: the
    /// text to judge is on the computer.
    pub fn start_on(&self, branch: &str, text: &str) -> Result<Begun> {
        self.ready()?;
        let trees = projects::direct(std::slice::from_ref(&self.root));
        let tree = trees.into_iter().find(|t| t.root == self.root && t.git);
        let tree = tree.context("the folder is no Git checkout, so it takes no branch")?;
        let mut request = Request::new(tree, Stores::user());
        request.branch = branch.into();
        request.phone = true;
        request.program = Program::Agent {
            name: self.agent.clone(),
            prompt: text.into(),
        };
        let mut prepared = request.prepare().map_err(Error::msg)?;
        while let Some((key, _)) = prepared.approval() {
            prepared.answer(key, None);
        }
        if prepared.copy_question().is_some() {
            prepared.answer_copy(false);
        }
        let created = prepared
            .run(&Arc::new(Progress::default()))
            .map_err(Error::msg)?;
        match (created.failure, created.session) {
            (None, Some(session)) => Ok(Begun {
                session,
                notes: created.notes,
            }),
            (failure, _) => bail!(
                "the worktree {} was created, but no agent runs in it: {}",
                created.path.display(),
                failure.unwrap_or_else(|| "it did not start".into())
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instruction_keeps_its_lines_and_never_becomes_a_command() {
        assert_eq!(
            instruction(" \n fix\n\tit\x1b[2J\u{202e} \n").unwrap(),
            "fix\n    it[2J"
        );
        for wrong in ["", " \u{200b}\n", "!ls", "\n \u{feff}！ls"] {
            assert!(instruction(wrong).is_err(), "{wrong:?}");
        }
        assert!(instruction(&"한".repeat(INSTRUCTION)).is_ok());
        assert!(instruction(&"한".repeat(INSTRUCTION + 1)).is_err());
    }

    #[test]
    fn a_word_from_an_old_list_names_nothing_else() {
        let project = |root: &str, agent: &str| Project {
            root: root.into(),
            agent: agent.into(),
        };
        let one = project("/a", "claude").id();
        assert_eq!(one, project("/a", "claude").id());
        assert_ne!(one, project("/a", "codex").id());
        assert_ne!(one, project("/ac", "laude").id());
        assert!(one.len() == 32 && one.bytes().all(|b| b.is_ascii_alphanumeric()));
    }

    #[test]
    fn a_folder_can_have_several_agents_and_lose_one() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        let all = |list: &[&str]| {
            change(&dir, |p| {
                *p = list
                    .iter()
                    .map(|a| Project {
                        root: "/gone".into(),
                        agent: (*a).into(),
                    })
                    .collect();
                Ok(())
            })
            .unwrap()
        };
        all(&["claude", "codex"]);
        assert!(forbid(&dir, "/gone", Some("gemini")).is_err());
        forbid(&dir, "/gone", Some("claude")).unwrap();
        assert_eq!(projects(&dir).unwrap()[0].agent, "codex");
        forbid(&dir, "/gone", None).unwrap();
        assert!(projects(&dir).unwrap().is_empty());
    }
}
