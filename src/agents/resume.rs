//! Which agent an earlier conversation belongs to, and the command that
//! continues it. A report names a command line and a record's path. Neither
//! runs: they only select a known agent and the number to give it.
use super::{
    catalog::{Agent, ID, conversation_id},
    options::NEVER,
};
use crate::{
    before::{self, Entry, Key, Once},
    project_settings::Stores,
    projects::Tree,
    sessions::Session,
    workspace::Record,
};
use std::path::Path;
use subline_terminal_proto::Agent as Report;

/// A conversation of an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    /// The program that reported it, such as `claude`.
    pub program: String,
    pub id: String,
}

/// The number at the end of a record's name, `8-4-4-4-12` hexadecimal digits.
fn uuid(stem: &str) -> Option<&str> {
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    let shape = |(i, b): (usize, u8)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_hexdigit(),
    };
    id.bytes().enumerate().all(shape).then_some(id)
}

fn from_record(path: &str) -> Option<Conversation> {
    let path = Path::new(path);
    let stem = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let id = uuid(stem)?;
    let program = if stem.starts_with("rollout-") {
        "codex"
    } else if id.len() == stem.len() && path.parent()?.parent()?.file_name()? == "projects" {
        "claude"
    } else {
        return None;
    };
    Some(Conversation {
        program: program.into(),
        id: id.into(),
    })
}

fn from_command(line: &str) -> Option<Conversation> {
    let mut words = line.split_ascii_whitespace();
    let program = words.next()?.rsplit('/').next()?;
    if !conversation_id(program) {
        return None;
    }
    while let Some(word) = words.next() {
        let id = match word.split_once('=') {
            Some(("--resume" | "--session", id)) => Some(id),
            _ if matches!(
                word,
                "--resume" | "-r" | "--session" | "resume" | "continue"
            ) =>
            {
                words.next()
            }
            _ => None,
        };
        if let Some(id) = id.filter(|id| conversation_id(id)) {
            return Some(Conversation {
                program: program.into(),
                id: id.into(),
            });
        }
    }
    None
}

/// None when neither text says which conversation it is.
pub fn conversation(resume: Option<&str>, transcript: Option<&str>) -> Option<Conversation> {
    resume
        .and_then(from_command)
        .or_else(|| transcript.and_then(from_record))
}

fn reported(report: &Report) -> Option<Conversation> {
    conversation(report.resume.as_deref(), report.transcript.as_deref())
}

/// The session in which the conversation runs now. Its newest report is the
/// current one, and only while an agent is in front.
pub fn alive(sessions: &[Session], wanted: &Conversation) -> Option<u64> {
    sessions
        .iter()
        .find(|s| {
            s.agent_program.is_some()
                && s.agents.first().and_then(reported).as_ref() == Some(wanted)
        })
        .map(|s| s.id)
}

/// Whether a session can still have the conversation it was started with. It
/// cannot once its agent is gone or reports another one.
pub fn may_have(session: &Session, wanted: &Conversation) -> bool {
    let now = session.agents.first().and_then(reported);
    session.agent_program.is_some() && now.is_none_or(|now| now == *wanted)
}

/// The agent whose own command this is. A user's entry can start the program
/// of a known agent by another path or with other options.
pub fn agent<'a>(agents: &'a [Agent], program: &str) -> Option<&'a Agent> {
    let runs = |a: &&Agent| a.program().rsplit('/').next() == Some(program);
    agents
        .iter()
        .find(|a| a.id == program)
        .or_else(|| agents.iter().find(runs))
}

/// The agent and the command that continues the conversation.
pub fn command<'a>(
    agents: &'a [Agent],
    wanted: &Conversation,
) -> Result<(&'a Agent, Vec<String>), String> {
    let agent = agent(agents, &wanted.program)
        .ok_or_else(|| format!("No agent named {} in slc agent list", wanted.program))?;
    if !agent.resume.iter().any(|word| word.contains(ID)) {
        return Err(format!("slc does not know how {} resumes", agent.name));
    }
    let command = agent
        .resume(&wanted.id)
        .ok_or("The conversation's number is not valid")?;
    Ok((agent, command))
}

impl Record {
    pub fn conversation(&self) -> Option<Conversation> {
        conversation(self.resume.as_deref(), self.transcript.as_deref())
    }
}

/// Start the agent again in the conversation's folder, or find the session that
/// has the conversation already. `told` says that the user saw it will ask
/// nothing. Reads the disk, so call it away from the input thread.
pub fn start(record: &Record, tree: &Tree, rows: &[Session], told: bool) -> Result<u64, String> {
    let wanted = record
        .conversation()
        .ok_or("The report does not say which conversation this was")?;
    let (agents, _) = super::catalog::all();
    let (agent, command) = command(&agents, &wanted)?;
    let folder = record.cwd.as_deref().map_or(&*tree.root, Path::new);
    if !folder.is_dir() {
        return Err(format!(
            "The conversation's folder is gone: {}",
            folder.display()
        ));
    }
    let entry = Entry {
        key: Key {
            daemon: String::new(),
            id: 0,
        },
        identity: None,
        name: agent.id.clone(),
        project: tree.project.clone(),
        root: tree.root.clone(),
        dir: Some(folder.to_owned()),
        agent: Some(wanted.program),
        conversation: Some(wanted.id),
        seen: crate::tasks::observe::now(),
        gone: None,
    };
    let settings = Stores::user().load(&tree.project);
    settings.readable()?;
    let options = settings.agent(&agent.id);
    if !told && options.resume_skips(agent) {
        return Err(format!(
            "{} {NEVER} here. Resume again to agree",
            agent.name
        ));
    }
    let launch = options.resume(agent, command)?;
    let start = || super::launcher::start(agent, &tree.project, folder, launch);
    match before::once(&entry, rows, start)? {
        Once::Started(id) | Once::Runs(id) => Ok(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::session_row;

    const ID1: &str = "0b1c2d3e-0000-4000-8000-000000000001";

    fn wanted(program: &str, id: &str) -> Option<Conversation> {
        Some(Conversation {
            program: program.into(),
            id: id.into(),
        })
    }

    fn fake(id: &str, resume: &[&str]) -> Agent {
        Agent {
            id: id.into(),
            name: id.into(),
            command: vec![id.into()],
            prompt: Default::default(),
            resume: resume.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_report_selects_a_program_and_a_number_and_nothing_else() {
        let line = |line| conversation(Some(line), None);
        assert_eq!(line("claude --resume a-1"), wanted("claude", "a-1"));
        assert_eq!(line("/x/codex resume a-1"), wanted("codex", "a-1"));
        assert_eq!(line("claude --resume=a-1"), wanted("claude", "a-1"));
        assert_eq!(line("claude --resume --yes"), None);
        assert_eq!(line("claude --resume $(rm)"), None);
        assert_eq!(line("claude; rm -r x"), None);
        let path = |path: &str| conversation(None, Some(path));
        assert_eq!(
            path(&format!("/h/.claude/projects/-w/{ID1}.jsonl")),
            wanted("claude", ID1)
        );
        assert_eq!(
            path(&format!(
                "/h/.codex/sessions/2026/01/02/rollout-2026-01-02T03-04-05-{ID1}.jsonl"
            )),
            wanted("codex", ID1)
        );
        assert_eq!(path(&format!("/h/other/{ID1}.jsonl")), None);
        assert_eq!(path("/h/.claude/projects/-w/한글.jsonl"), None);
    }

    #[test]
    fn the_command_is_the_agents_own() {
        let agents = [
            fake("claude", &["/opt/claude", "--resume", "{id}"]),
            fake("amp", &[]),
        ];
        let of = |program: &str| command(&agents, &wanted(program, "a-1").unwrap());
        assert_eq!(of("claude").unwrap().1, ["/opt/claude", "--resume", "a-1"]);
        assert!(of("amp").unwrap_err().contains("does not know how"));
        assert!(of("rm").unwrap_err().contains("No agent named rm"));
    }

    #[test]
    fn only_the_newest_report_of_a_running_agent_is_alive() {
        let report = |id: &str| Report {
            transcript: None,
            resume: Some(format!("claude --resume {id}")),
            cwd: None,
            at_ms: 0,
        };
        let mut session = session_row(4, None, Path::new("/"));
        session.agents = vec![report("new"), report("old")];
        let find = |s: &Session, id| alive(std::slice::from_ref(s), &wanted("claude", id).unwrap());
        assert_eq!(find(&session, "new"), None);
        session.agent_program = Some("claude".into());
        assert_eq!(find(&session, "new"), Some(4));
        assert_eq!(find(&session, "old"), None);
    }
}
