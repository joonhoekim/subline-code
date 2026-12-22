//! The coding agents this machine can start. The list of known ones follows
//! their public documentation. The user's file can add, change and hide.
use crate::{config::setting, config_dir};
use serde::Deserialize;
use std::{
    env,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub const FILE: &str = "agents.json";
/// The system refuses a longer argument.
const PROMPT_LIMIT: usize = 100 * 1024;
pub const ID: &str = "{id}";

/// How an agent takes a first prompt and still stays interactive.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Prompt {
    /// The last argument.
    Argument,
    /// An option, joined with `=` so that a leading hyphen stays text.
    Option(String),
    /// Only by typing it once the agent runs.
    #[default]
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    pub prompt: Prompt,
    /// The whole command that continues a conversation, with `{id}` in place
    /// of its number. Empty when the agent has none.
    pub resume: Vec<String>,
}

struct Known {
    id: &'static str,
    name: &'static str,
    command: &'static [&'static str],
    prompt: fn() -> Prompt,
    resume: &'static [&'static str],
}

const fn known(
    id: &'static str,
    name: &'static str,
    command: &'static [&'static str],
    prompt: fn() -> Prompt,
    resume: &'static [&'static str],
) -> Known {
    Known {
        id,
        name,
        command,
        prompt,
        resume,
    }
}

fn argument() -> Prompt {
    Prompt::Argument
}
fn none() -> Prompt {
    Prompt::None
}

#[rustfmt::skip]
const KNOWN: &[Known] = &[
    known("claude", "Claude Code", &["claude"], argument, &["claude", "--resume", ID]),
    known("codex", "Codex", &["codex"], argument, &["codex", "resume", ID]),
    known("gemini", "Gemini CLI", &["gemini"], || Prompt::Option("--prompt-interactive".into()), &["gemini", "--resume", ID]),
    known("opencode", "OpenCode", &["opencode"], || Prompt::Option("--prompt".into()), &["opencode", "--session", ID]),
    known("copilot", "Copilot CLI", &["copilot"], none, &["copilot", "--resume", ID]),
    known("cursor-agent", "Cursor Agent", &["cursor-agent"], argument, &["cursor-agent", "--resume", ID]),
    known("amp", "Amp", &["amp"], none, &["amp", "threads", "continue", ID]),
    // Its --message option answers once and exits.
    known("aider", "Aider", &["aider"], none, &[]),
    known("goose", "Goose", &["goose", "session"], none, &[]),
    known("qwen", "Qwen Code", &["qwen"], || Prompt::Option("--prompt-interactive".into()), &["qwen", "--resume", ID]),
    known("crush", "Crush", &["crush"], none, &[]),
    known("droid", "Droid", &["droid"], argument, &["droid", "--resume", ID]),
];

/// One entry of the user's file. Names left out keep the known value.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    name: Option<String>,
    command: Option<Vec<String>>,
    prompt: Option<Prompt>,
    resume: Option<Vec<String>>,
    #[serde(default)]
    hidden: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserFile {
    agents: Vec<Entry>,
}

fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let file: UserFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (i, entry) in file.agents.iter().enumerate() {
        let new = !KNOWN.iter().any(|k| k.id == entry.id);
        let problem = if entry.id.is_empty() || entry.id.chars().any(char::is_control) {
            "needs an id"
        } else if file.agents[..i].iter().any(|e| e.id == entry.id) {
            "is listed twice"
        } else if new && !entry.hidden && entry.command.is_none() {
            "needs a command"
        } else if entry
            .command
            .as_ref()
            .is_some_and(|c| c.first().is_none_or(String::is_empty))
        {
            "has an empty command"
        } else if entry
            .resume
            .as_ref()
            .is_some_and(|r| !r.is_empty() && !r.iter().any(|word| word.contains(ID)))
        {
            "needs {id} in its resume command"
        } else {
            continue;
        };
        return Err(format!("agent {:?} {problem}", entry.id));
    }
    Ok(file.agents)
}

fn merge(entries: Vec<Entry>) -> Vec<Agent> {
    let words = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let mut agents: Vec<_> = KNOWN
        .iter()
        .map(|k| Agent {
            id: k.id.into(),
            name: k.name.into(),
            command: words(k.command),
            prompt: (k.prompt)(),
            resume: words(k.resume),
        })
        .collect();
    for entry in entries {
        let index = agents.iter().position(|a| a.id == entry.id);
        if entry.hidden {
            if let Some(i) = index {
                agents.remove(i);
            }
            continue;
        }
        let i = index.unwrap_or_else(|| {
            agents.push(Agent {
                id: entry.id.clone(),
                name: entry.id.clone(),
                command: vec![],
                prompt: Prompt::None,
                resume: vec![],
            });
            agents.len() - 1
        });
        let agent = &mut agents[i];
        if let Some(name) = entry.name {
            agent.name = crate::sessions::clean(&name);
        }
        if let Some(command) = entry.command {
            agent.command = command;
        }
        if let Some(prompt) = entry.prompt {
            agent.prompt = prompt;
        }
        if let Some(resume) = entry.resume {
            agent.resume = resume;
        }
    }
    agents
}

/// Every agent slc knows how to start, installed or not. A file that cannot
/// be used leaves the known ones, with the reason.
pub fn all() -> (Vec<Agent>, Option<String>) {
    let entries = setting(FILE).and_then(|text| {
        parse(text.as_deref().unwrap_or(r#"{"agents":[]}"#))
            .map_err(|e| format!("slc/{FILE} · {e}"))
    });
    match entries {
        Ok(entries) => (merge(entries), None),
        Err(e) => (merge(vec![]), Some(e)),
    }
}

/// The agents this machine can start now. Looks at the disk, so call it away
/// from the input thread.
pub fn catalog() -> Vec<Agent> {
    let (agents, _) = all();
    agents.into_iter().filter(Agent::installed).collect()
}

/// The names `command` takes, for messages.
pub fn names() -> String {
    let (agents, _) = all();
    let names: Vec<_> = agents.iter().map(|a| a.id.as_str()).collect();
    names.join(", ")
}

pub fn find(name: &str) -> Result<Agent, String> {
    let (agents, _) = all();
    let agent = agents.into_iter().find(|a| a.id == name);
    agent.ok_or_else(|| format!("Unknown agent {name:?}. Use one of {}", names()))
}

/// Whether the agent could start with this prompt once it is installed.
pub fn check(name: &str, prompt: &str) -> Result<(), String> {
    find(name)?.start(prompt).map(drop)
}

/// Where the user's file is, for messages.
pub fn file() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(FILE))
}

fn runs(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl Agent {
    pub fn program(&self) -> &str {
        self.command.first().map_or("", String::as_str)
    }

    /// Whether it is one of the list here and not the user's own command, of
    /// which nothing is known.
    pub fn known(&self) -> bool {
        let program = |k: &&Known| k.id == self.id && k.command[0] == self.program();
        KNOWN.iter().any(|k| program(&k))
    }

    pub fn installed(&self) -> bool {
        self.path().is_some()
    }

    /// The file that its program is, by its absolute path.
    pub fn path(&self) -> Option<PathBuf> {
        let program = Path::new(self.program());
        if program.is_absolute() {
            return Some(program.to_owned()).filter(|p| runs(p));
        }
        // A relative path would mean another program in every folder.
        if program.components().count() != 1 {
            return None;
        }
        let path = env::var_os("PATH")?;
        let mut files = env::split_paths(&path).filter(|dir| dir.is_absolute());
        files.find_map(|dir| Some(dir.join(program)).filter(|p| runs(p)))
    }

    pub fn missing(&self) -> String {
        format!(
            "{} is not installed ({} not on PATH)",
            self.name,
            self.program()
        )
    }

    /// The command that continues conversation `id`.
    pub fn resume(&self, id: &str) -> Option<Vec<String>> {
        (!self.resume.is_empty() && conversation_id(id)).then(|| {
            let words = self.resume.iter();
            words.map(|word| word.replace(ID, id)).collect()
        })
    }

    /// The command that starts it, with an optional first prompt.
    pub fn start(&self, prompt: &str) -> Result<Vec<String>, String> {
        let prompt = prompt.trim();
        let mut command = self.command.clone();
        if prompt.is_empty() {
            return Ok(command);
        }
        if prompt.len() > PROMPT_LIMIT || prompt.contains('\0') {
            return Err("Use a prompt of up to 100 KB of text".into());
        }
        match &self.prompt {
            Prompt::Argument => {
                // Otherwise a hyphen starts an option, and a single word can
                // be the name of a subcommand.
                command.extend(["--".into(), prompt.into()]);
            }
            Prompt::Option(option) => command.push(format!("{option}={prompt}")),
            Prompt::None => {
                return Err(format!(
                    "{} takes no prompt at the start. Type it once it runs",
                    self.name
                ));
            }
        }
        Ok(command)
    }
}

/// Whether text can be the number of a conversation. It comes from a record
/// or a report, so it must not be able to be an option or a path.
pub fn conversation_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents(text: &str) -> Vec<Agent> {
        merge(parse(text).unwrap())
    }

    #[test]
    fn the_users_file_adds_changes_and_hides() {
        let list = agents(
            r#"{"agents":[
                {"id":"claude","name":"Claude (plan)","command":["claude","--permission-mode","plan"]},
                {"id":"codex","hidden":true},
                {"id":"mine","command":["/opt/mine","run"],"prompt":{"option":"--ask"},"resume":["/opt/mine","--at","{id}"]}
            ]}"#,
        );
        let find = |id: &str| list.iter().find(|a| a.id == id);
        let claude = find("claude").unwrap();
        assert_eq!(claude.name, "Claude (plan)");
        assert_eq!(claude.prompt, Prompt::Argument, "kept");
        assert!(find("codex").is_none());
        let mine = find("mine").unwrap();
        assert_eq!(
            mine.start("-x\ny").unwrap(),
            ["/opt/mine", "run", "--ask=-x\ny"]
        );
        assert_eq!(mine.resume, ["/opt/mine", "--at", "{id}"]);
        assert_eq!(mine.name, "mine");
    }

    #[test]
    fn a_mistake_in_the_file_names_the_agent() {
        for (text, message) in [
            (r#"{"agents":[{"id":"x"}]}"#, "\"x\" needs a command"),
            (r#"{"agents":[{"id":"x","command":[]}]}"#, "empty command"),
            (r#"{"agents":[{"id":"amp"},{"id":"amp"}]}"#, "twice"),
            (r#"{"agents":[{"id":"amp","resume":["amp"]}]}"#, "{id}"),
            (r#"{"agents":[{"id":"amp","colour":1}]}"#, "colour"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn a_prompt_is_one_argument_and_never_an_option_or_a_subcommand() {
        let list = merge(vec![]);
        let find = |id: &str| list.iter().find(|a| a.id == id).unwrap();
        assert_eq!(find("claude").start(" \n").unwrap(), ["claude"]);
        assert_eq!(
            find("claude").start("--help").unwrap(),
            ["claude", "--", "--help"]
        );
        assert_eq!(
            find("codex").start("exec").unwrap(),
            ["codex", "--", "exec"]
        );
        assert_eq!(
            find("gemini").start("-x").unwrap(),
            ["gemini", "--prompt-interactive=-x"]
        );
        assert!(find("aider").start("hi").unwrap_err().contains("Aider"));
        assert!(find("claude").start(&"x".repeat(PROMPT_LIMIT + 1)).is_err());
    }

    #[test]
    fn a_conversation_number_cannot_become_an_option_or_a_path() {
        let list = merge(vec![]);
        assert_eq!(
            list[1].resume("0199-ab").unwrap(),
            ["codex", "resume", "0199-ab"]
        );
        for id in ["", "--help", "a b", "../x", "a;b", "a\n"] {
            assert!(list[0].resume(id).is_none(), "{id:?}");
        }
    }

    #[test]
    fn only_an_executable_file_counts_as_installed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool");
        std::fs::write(&path, "").unwrap();
        let mut agent = merge(vec![]).remove(0);
        agent.command = vec![path.to_str().unwrap().into()];
        assert!(!agent.installed());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(agent.installed());
        agent.command = vec!["./tool".into()];
        assert!(!agent.installed());
    }
}
