//! How an agent starts: model, effort, permissions, further arguments and
//! variables. The user keeps defaults in `defaults.toml`, a project in its
//! settings, and the dialog can differ from both once. Names of models come
//! from the program itself or from the user, never from a list here.
use super::catalog::Agent;
use crate::project_settings::{Settings, variable};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, process::Command, time::Duration};
use subline_forge::run::{self, Failure, Limits};
use subline_terminal_proto::program;

/// None leaves a choice to the next place that has one. An empty text is the
/// agent's own default, chosen on purpose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// The names of the options, as commands and files have them.
pub const NAMES: [&str; 4] = ["model", "effort", "permissions", "args"];

/// One way to treat what an agent may do without asking.
#[derive(Debug, PartialEq)]
pub struct Mode {
    pub id: &'static str,
    args: &'static [&'static str],
}

impl Mode {
    pub fn label(&self) -> &'static str {
        match self.id {
            "plan" => "Plans, changes nothing",
            "ask" => "Asks first",
            "edits" => "Edits files, asks for the rest",
            "auto" => "Decides itself what to ask",
            _ => NEVER,
        }
    }

    /// Nobody is asked before anything runs.
    pub fn skips(&self) -> bool {
        self.id == SKIP
    }
}

pub const SKIP: &str = "skip";
const ASKS: &str = "ask";
/// What every place says where an agent starts that asks nothing.
pub const NEVER: &str = "NEVER ASKS PERMISSION";

/// How a value becomes an argument.
#[derive(Debug, PartialEq)]
enum Way {
    /// `--name=value`, so that a leading hyphen stays part of the value.
    Joined(&'static str),
    /// `-c name=value`, the form of Codex for its settings.
    Setting(&'static str),
}

/// What the command line of a known agent takes, from its `--help`.
#[derive(Debug, PartialEq)]
pub struct Abilities {
    model: Option<Way>,
    effort: Option<Way>,
    /// Levels to offer. Another word can be typed.
    pub efforts: &'static [&'static str],
    pub modes: &'static [Mode],
    /// Arguments that make the program print its models.
    models: &'static [&'static str],
    /// Arguments that skip the questions like the mode does, in the forms a
    /// person writes. One as `--name=value` can also be two words.
    skipping: &'static [&'static str],
    /// Options whose value holds settings, and the settings that do the same.
    carrying: (&'static [&'static str], &'static [&'static str]),
    /// Other names of the options in `modes`.
    short: &'static [(&'static str, &'static str)],
}

const NOTHING: Abilities = Abilities {
    model: None,
    effort: None,
    efforts: &[],
    modes: &[],
    models: &[],
    skipping: &[],
    carrying: (&[], &[]),
    short: &[],
};

const fn mode(id: &'static str, args: &'static [&'static str]) -> Mode {
    Mode { id, args }
}

#[rustfmt::skip]
const CLAUDE: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    effort: Some(Way::Joined("--effort")),
    efforts: &["low", "medium", "high", "xhigh", "max"],
    modes: &[
        mode("plan", &["--permission-mode=plan"]),
        mode("ask", &["--permission-mode=manual"]),
        mode("edits", &["--permission-mode=acceptEdits"]),
        mode("auto", &["--permission-mode=auto"]),
        mode(SKIP, &["--permission-mode=bypassPermissions"]),
    ],
    skipping: &["--dangerously-skip-permissions", "--permission-mode=bypassPermissions"],
    carrying: (&["--settings"], &["defaultMode:bypassPermissions"]),
    ..NOTHING
};
#[rustfmt::skip]
const CODEX: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    effort: Some(Way::Setting("model_reasoning_effort")),
    efforts: &["low", "medium", "high", "xhigh"],
    modes: &[
        mode("plan", &["--sandbox=read-only", "--ask-for-approval=on-request"]),
        mode("ask", &["--sandbox=workspace-write", "--ask-for-approval=on-request"]),
        mode("auto", &["--approve-for-me"]),
        mode(SKIP, &["--dangerously-bypass-approvals-and-sandbox"]),
    ],
    models: &["debug", "models"],
    // Without a sandbox there is nothing left that it would ask about.
    skipping: &["--dangerously-bypass-approvals-and-sandbox", "--yolo", "--ask-for-approval=never", "-a=never",
        "--sandbox=danger-full-access", "-s=danger-full-access"],
    carrying: (&["--config", "-c"], &["approval_policy=never", "sandbox_mode=danger-full-access"]),
    short: &[("-a", "--ask-for-approval"), ("-s", "--sandbox")],
};
const YOLO: &[&str] = &["--yolo", "-y", "--approval-mode=yolo"];
#[rustfmt::skip]
const GEMINI: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    modes: &[
        mode("plan", &["--approval-mode=plan"]),
        mode("ask", &["--approval-mode=default"]),
        mode("edits", &["--approval-mode=auto_edit"]),
        mode(SKIP, &["--approval-mode=yolo"]),
    ],
    skipping: YOLO,
    ..NOTHING
};
#[rustfmt::skip]
const QWEN: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    modes: &[
        mode("plan", &["--approval-mode=plan"]),
        mode("ask", &["--approval-mode=default"]),
        mode("edits", &["--approval-mode=auto-edit"]),
        mode("auto", &["--approval-mode=auto"]),
        mode(SKIP, &["--approval-mode=yolo"]),
    ],
    skipping: YOLO,
    ..NOTHING
};
const OPENCODE: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    modes: &[mode(SKIP, &["--auto"])],
    skipping: &["--auto"],
    models: &["models"],
    ..NOTHING
};
#[rustfmt::skip]
const COPILOT: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    effort: Some(Way::Joined("--reasoning-effort")),
    efforts: &["none", "minimal", "low", "medium", "high", "xhigh"],
    modes: &[mode("plan", &["--mode=plan"]), mode(SKIP, &["--allow-all"])],
    skipping: &["--allow-all", "--allow-all-tools", "--yolo"],
    ..NOTHING
};
#[rustfmt::skip]
const CURSOR: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    modes: &[
        mode("plan", &["--mode=plan"]),
        mode("auto", &["--auto-review"]),
        mode(SKIP, &["--force"]),
    ],
    models: &["--list-models"],
    skipping: &["--force", "-f", "--yolo"],
    ..NOTHING
};
const AMP: Abilities = Abilities {
    model: Some(Way::Joined("--model")),
    effort: Some(Way::Joined("--effort")),
    skipping: &["--dangerously-allow-all"],
    ..NOTHING
};
const CRUSH: Abilities = Abilities {
    modes: &[mode(SKIP, &["--yolo"])],
    skipping: &["--yolo", "-y"],
    ..NOTHING
};

/// An entry of the user's own can start a known program under another name.
pub fn abilities(agent: &Agent) -> &'static Abilities {
    let program = agent.program().rsplit('/').next().unwrap_or_default();
    match of(&agent.id) {
        found if *found == NOTHING => of(program),
        found => found,
    }
}

fn of(id: &str) -> &'static Abilities {
    match id {
        "claude" => &CLAUDE,
        "codex" => &CODEX,
        "gemini" => &GEMINI,
        "qwen" => &QWEN,
        "opencode" => &OPENCODE,
        "copilot" => &COPILOT,
        "cursor-agent" => &CURSOR,
        "amp" => &AMP,
        "crush" => &CRUSH,
        _ => &NOTHING,
    }
}

impl Abilities {
    pub fn takes(&self, option: &str) -> bool {
        match option {
            "model" => self.model.is_some(),
            "effort" => self.effort.is_some(),
            "permissions" => !self.modes.is_empty(),
            _ => true,
        }
    }

    pub fn mode(&self, id: &str) -> Option<&'static Mode> {
        self.modes.iter().find(|m| m.id == id)
    }

    /// Where `words` skip the questions, each with its length in words.
    fn skipped(&self, words: &[String]) -> Vec<(usize, usize)> {
        let next = |i: usize| words.get(i + 1).map(String::as_str);
        let length = |i: usize, word: &str| {
            let (options, settings) = self.carrying;
            let mut carried = options.iter().filter_map(|name| value(name, word, next(i)));
            if let Some((value, length)) = carried.next() {
                let mut plain = value.to_owned();
                plain.retain(|c| !c.is_whitespace() && !matches!(c, '"' | '\''));
                return settings.iter().any(|s| plain.contains(s)).then_some(length);
            }
            self.skipping
                .iter()
                .find_map(|skip| match skip.split_once('=') {
                    _ if *skip == word => Some(1),
                    Some((name, wanted)) => value(name, word, next(i))
                        .and_then(|(value, length)| (value == wanted).then_some(length)),
                    None => None,
                })
        };
        let found = words.iter().enumerate();
        found
            .filter_map(|(i, w)| Some((i, length(i, w)?)))
            .collect()
    }
}

/// The value that `word` gives to the option `name`, and how many words that
/// takes: `--name=value`, `--name value`, and `-nvalue` for a short one.
fn value<'a>(name: &str, word: &'a str, next: Option<&'a str>) -> Option<(&'a str, usize)> {
    match word.strip_prefix(name)? {
        "" => Some((next?, 2)),
        rest => match rest.strip_prefix('=') {
            Some(value) => Some((value, 1)),
            None => (name.len() == 2).then_some((rest, 1)),
        },
    }
}

/// What to run, and the variables beside those of the project.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub command: Vec<String>,
    pub vars: Vec<Vec<u8>>,
}

fn plain(name: &str, value: &str) -> Result<(), String> {
    let odd = |c: char| c.is_control() || crate::project_settings::hidden(c);
    match value.len() > 1000 || value.chars().any(odd) {
        true => Err(format!("Use one line of plain text for {name}")),
        false => Ok(()),
    }
}

impl Options {
    /// These, with `below` where they leave the choice.
    pub fn over(self, below: &Self) -> Self {
        let mut env = below.env.clone();
        env.extend(self.env);
        Self {
            model: self.model.or_else(|| below.model.clone()),
            effort: self.effort.or_else(|| below.effort.clone()),
            permissions: self.permissions.or_else(|| below.permissions.clone()),
            args: self.args.or_else(|| below.args.clone()),
            env,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The text of an option as a person types it. None while nothing is set.
    pub fn text(&self, name: &str) -> Option<String> {
        match name {
            "model" => self.model.clone(),
            "effort" => self.effort.clone(),
            "permissions" => self.permissions.clone(),
            "args" => self.args.as_deref().map(program::line),
            _ => self.env.get(name.strip_prefix("env.")?).cloned(),
        }
    }

    /// The value of one option may be unusable for any agent.
    pub fn plain(&self) -> Result<(), String> {
        for (name, value) in [
            ("model", &self.model),
            ("effort", &self.effort),
            ("permissions", &self.permissions),
        ] {
            plain(name, value.as_deref().unwrap_or_default())?;
        }
        Ok(())
    }

    /// Set one option by name. None takes the choice back.
    pub fn set(&mut self, name: &str, value: Option<Vec<String>>) -> Result<(), String> {
        if name == "args" {
            self.args = value;
            return Ok(());
        }
        let one = match value {
            None => None,
            Some(mut words) if words.len() == 1 => words.pop(),
            Some(_) => return Err(format!("Use one value for {name}")),
        };
        match name {
            "model" => self.model = one,
            "effort" => self.effort = one,
            "permissions" => self.permissions = one,
            _ => {
                let name = name.strip_prefix("env.").ok_or_else(|| {
                    format!(
                        "Unknown option {name:?}. Use one of {} or env.NAME",
                        NAMES.join(", ")
                    )
                })?;
                match one {
                    Some(value) => {
                        variable(name, &value)?;
                        self.env.insert(name.into(), value);
                    }
                    None => drop(self.env.remove(name)),
                }
            }
        }
        Ok(())
    }

    /// Whether `agent` can start with these.
    pub fn check(&self, agent: &Agent) -> Result<(), String> {
        self.arguments(agent)?;
        for (name, value) in &self.env {
            variable(name, value)?;
        }
        Ok(())
    }

    fn arguments(&self, agent: &Agent) -> Result<Vec<String>, String> {
        let abilities = abilities(agent);
        let agent = &agent.name;
        let mut words = vec![];
        for (name, value, way) in [
            ("model", &self.model, &abilities.model),
            ("effort", &self.effort, &abilities.effort),
        ] {
            let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
                continue;
            };
            plain(name, value)?;
            match way {
                Some(Way::Joined(option)) => words.push(format!("{option}={value}")),
                Some(Way::Setting(key)) => words.extend(["-c".into(), format!("{key}={value}")]),
                None => {
                    return Err(format!(
                        "slc does not know how {agent} takes a {name}. Use args"
                    ));
                }
            }
        }
        if let Some(id) = self.permissions.as_deref().filter(|id| !id.is_empty()) {
            let mode = abilities.mode(id).ok_or_else(|| {
                let known: Vec<_> = abilities.modes.iter().map(|m| m.id).collect();
                match known.is_empty() {
                    true => format!("slc knows no permission modes of {agent}. Use args"),
                    false => format!("Permissions of {agent} are one of {}", known.join(", ")),
                }
            })?;
            words.extend(mode.args.iter().map(|a| (*a).to_owned()));
        }
        for word in self.args.iter().flatten() {
            if word.contains('\0') || word.len() > 100_000 {
                return Err("An argument is too long or not text".into());
            }
            words.push(word.clone());
        }
        Ok(words)
    }

    fn vars(&self) -> Vec<Vec<u8>> {
        let line = |(name, value): (&String, &String)| format!("{name}={value}").into_bytes();
        self.env.iter().map(line).collect()
    }

    /// The command of a new conversation.
    pub fn launch(&self, agent: &Agent, prompt: &str) -> Result<Launch, String> {
        self.check(agent)?;
        let mut with = agent.clone();
        with.command.extend(self.arguments(agent)?);
        Ok(Launch {
            command: with.start(prompt)?,
            vars: self.vars(),
        })
    }

    /// The same for one that goes on. It keeps the model and the effort it
    /// had, which the user may have chosen for it alone.
    pub fn resume(&self, agent: &Agent, mut command: Vec<String>) -> Result<Launch, String> {
        self.check(agent)?;
        let kept = Self {
            model: None,
            effort: None,
            ..self.clone()
        };
        command.extend(kept.arguments(agent)?);
        Ok(Launch {
            command,
            vars: self.vars(),
        })
    }

    /// One line for a person: what differs from the agent's own defaults.
    pub fn summary(&self, agent: &Agent) -> String {
        let mut parts = vec![];
        // The first words are the ones a small window has room for.
        let skips = self.skips(agent);
        if skips {
            parts.push(NEVER.to_owned());
        }
        for value in [&self.model, &self.effort].into_iter().flatten() {
            if !value.is_empty() {
                parts.push(value.clone());
            }
        }
        if let Some(mode) = self
            .permissions
            .as_deref()
            .filter(|m| !m.is_empty() && !skips)
        {
            let label = abilities(agent).mode(mode).map_or(mode, |m| m.label());
            parts.push(label.to_owned());
        }
        if let Some(args) = self.args.as_deref().filter(|a| !a.is_empty()) {
            parts.push(program::line(args));
        }
        parts.extend(self.env.keys().map(|name| format!("${name}")));
        match parts.is_empty() {
            true => "The agent's own defaults".into(),
            false => crate::sessions::clean(&parts.join(" · ")),
        }
    }

    /// Whether the agent will ask nobody, by its mode, by an argument or by
    /// the command the user wrote for it.
    pub fn skips(&self, agent: &Agent) -> bool {
        self.skips_with(agent, &agent.command)
    }

    fn skips_with(&self, agent: &Agent, command: &[String]) -> bool {
        let known = abilities(agent);
        let written = |words: &[String]| !known.skipped(words).is_empty();
        self.permissions.as_deref() == Some(SKIP)
            || written(command)
            || self.args.as_deref().is_some_and(written)
    }

    /// Whether these are what makes the agent ask nobody, and not `below` or
    /// its command, which are the user's.
    pub fn adds_skipping(&self, below: &Self, agent: &Agent) -> bool {
        !below.skips(agent) && self.clone().over(below).skips(agent)
    }

    /// The same as `skips` for a conversation that goes on, with the command for that.
    pub fn resume_skips(&self, agent: &Agent) -> bool {
        self.skips_with(agent, &agent.resume)
    }

    /// The same without what skips the questions. Where nothing else is chosen
    /// the agent is told to ask, because its own settings can say otherwise.
    pub fn asking(mut self, agent: &Agent) -> Self {
        let known = abilities(agent);
        self.permissions
            .take_if(|mode| *mode == SKIP || mode.is_empty());
        if let Some(args) = &mut self.args {
            for (at, length) in known.skipped(args).into_iter().rev() {
                args.drain(at..at + length);
            }
        }
        let Some(ask) = known.mode(ASKS).filter(|_| self.permissions.is_none()) else {
            return self;
        };
        let words = || agent.command.iter().chain(self.args.iter().flatten());
        let names = |arg: &str| {
            let long = arg.split('=').next().unwrap_or(arg).to_owned();
            let short = known.short.iter().find(|(_, l)| *l == long);
            (long, short.map(|(short, _)| *short))
        };
        // A program can refuse an option that it gets twice.
        let given = |arg: &str| {
            let (long, short) = names(arg);
            words().any(|w| {
                w.split('=').next() == Some(&long) || short.is_some_and(|s| w.starts_with(s))
            })
        };
        let missing: Vec<_> = ask.args.iter().filter(|a| !given(a)).collect();
        if missing.len() == ask.args.len() {
            self.permissions = Some(ASKS.into());
        } else if !missing.is_empty() {
            let missing: Vec<_> = missing.into_iter().map(|a| (*a).to_owned()).collect();
            self.args.get_or_insert_default().extend(missing);
        }
        self
    }

    /// Whether slc can tell the agent to ask. The others do what their own
    /// settings say.
    pub fn told(agent: &Agent) -> bool {
        abilities(agent).mode(ASKS).is_some()
    }
}

/// What starting the agent of that name runs, with its defaults here.
pub fn launch(name: &str, prompt: &str, settings: &Settings) -> Result<Launch, String> {
    let agent = super::catalog::find(name)?;
    if !agent.installed() {
        return Err(agent.missing());
    }
    settings.readable()?;
    settings.agent(&agent.id).launch(&agent, prompt)
}

/// The same for a start whose words are not the user's own in full: a brief
/// with text of others in it, or a message from a phone, which is a weaker
/// proof of the user than the keyboard. The agent asks before it acts,
/// whatever the user chose for other starts.
pub fn launch_asking(name: &str, prompt: &str, settings: &Settings) -> Result<Launch, String> {
    let agent = super::catalog::find(name)?;
    if !agent.installed() {
        return Err(agent.missing());
    }
    settings.readable()?;
    let options = settings.agent(&agent.id).asking(&agent);
    asks(&agent)?;
    options.launch(&agent, prompt)
}

/// Refuse an agent whose own command skips the questions.
pub fn asks(agent: &Agent) -> Result<(), String> {
    match Options::default().skips(agent) {
        true => Err(format!(
            "The command for {} never asks permission",
            agent.name
        )),
        false => Ok(()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    /// Levels it supports, where the program says so.
    pub efforts: Vec<String>,
}

const ASK: Limits = Limits {
    time: Duration::from_secs(20),
    bytes: 8 * 1024 * 1024,
};

pub fn lists_models(agent: &Agent) -> bool {
    !abilities(agent).models.is_empty()
}

/// Ask the program for its models. None for one that has no such command.
/// Runs it, so call this only for the user and away from the input thread.
pub fn models(agent: &Agent) -> Option<Result<Vec<Model>, String>> {
    let args = abilities(agent).models;
    if args.is_empty() {
        return None;
    }
    let name = &agent.name;
    let result = run::run(Command::new(agent.program()).args(args), ASK);
    Some(match result {
        Ok(out) if out.success => {
            let models = listed(&String::from_utf8_lossy(&out.stdout));
            match models.is_empty() {
                true => Err(format!("{name} listed no models")),
                false => Ok(models),
            }
        }
        Ok(out) => {
            let line = out.stderr.lines().rev().find(|l| !l.trim().is_empty());
            Err(format!("{name} · {}", line.unwrap_or("no list of models")))
        }
        Err(Failure::Missing) => Err(agent.missing()),
        Err(Failure::Timeout) => Err(format!("{name} took too long to list its models")),
        Err(Failure::TooLarge) => Err(format!("{name} printed too much")),
        Err(Failure::Other(e)) => Err(e),
    })
}

/// Codex prints JSON, the others a line for each with the name first.
fn listed(text: &str) -> Vec<Model> {
    let name_ok = |name: &str| plain("model", name).is_ok() && !name.is_empty();
    if let Ok(all) = serde_json::from_str::<serde_json::Value>(text) {
        let models = all["models"].as_array().into_iter().flatten();
        return models
            .filter(|m| m["visibility"] != "hide")
            .filter_map(|m| {
                let levels = m["supported_reasoning_levels"].as_array();
                let levels = levels.into_iter().flatten();
                Some(Model {
                    name: m["slug"].as_str().filter(|n| name_ok(n))?.into(),
                    efforts: levels
                        .filter_map(|l| Some(l["effort"].as_str()?.to_owned()))
                        .collect(),
                })
            })
            .collect();
    }
    let mut found: Vec<Model> = vec![];
    for line in text.lines() {
        // A heading has several words without a mark between name and label.
        let mut words = line.split_whitespace();
        let (Some(name), rest) = (words.next(), words.next()) else {
            continue;
        };
        if name_ok(name) && matches!(rest, None | Some("-" | "–")) && !name.ends_with(':') {
            found.push(Model {
                name: name.into(),
                efforts: vec![],
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agents::catalog::Prompt, testing::agent_named};

    fn options(pairs: &[(&str, &str)]) -> Options {
        let mut options = Options::default();
        for (name, value) in pairs {
            options.set(name, Some(program::words(value))).unwrap();
        }
        options
    }

    #[test]
    fn a_brief_with_text_of_others_never_starts_an_agent_that_does_not_ask() {
        let temp = tempfile::tempdir().unwrap();
        let stores = crate::project_settings::Stores::at(temp.path());
        let skip = |o: &mut Options| o.set("permissions", Some(vec![SKIP.into()]));
        let everywhere = crate::project_settings::Place::Everywhere;
        stores
            .change_agent(temp.path(), everywhere, "claude", skip)
            .unwrap();
        let settings = stores.load(temp.path());
        let mut claude = agent_named("claude");
        claude.prompt = Prompt::Argument;
        let usual = settings.agent("claude").launch(&claude, "fix").unwrap();
        assert!(usual.command.iter().any(|w| w.contains("bypass")));
        // Its own settings may turn the questions off, so it is told to ask.
        let asking = settings.agent("claude").asking(&claude);
        let asking = asking.launch(&claude, "fix").unwrap().command;
        assert_eq!(asking[1..], ["--permission-mode=manual", "--", "fix"]);
        assert!(asks(&claude).is_ok());
        claude.command.push("--dangerously-skip-permissions".into());
        assert!(asks(&claude).is_err());
    }

    #[test]
    fn choices_become_the_agents_own_arguments_before_the_prompt() {
        let mut claude = agent_named("claude");
        claude.prompt = Prompt::Argument;
        let chosen = options(&[
            ("model", "-x"),
            ("effort", "high"),
            ("permissions", "edits"),
            ("args", "--add-dir '/a b'"),
            ("env.A", "1"),
        ]);
        let launch = chosen.launch(&claude, "fix").unwrap();
        let expected = [
            "claude",
            "--model=-x",
            "--effort=high",
            "--permission-mode=acceptEdits",
            "--add-dir",
            "/a b",
            "--",
            "fix",
        ];
        assert_eq!(launch.command, expected);
        assert_eq!(launch.vars, [b"A=1".to_vec()]);
        let codex = options(&[("effort", "high")]).launch(&agent_named("codex"), "");
        let expected = ["codex", "-c", "model_reasoning_effort=high"];
        assert_eq!(codex.unwrap().command, expected);
    }

    #[test]
    fn a_conversation_that_goes_on_keeps_its_model() {
        let chosen = options(&[("model", "m"), ("effort", "low"), ("permissions", "plan")]);
        let command = vec!["claude".into(), "--resume".into(), "1".into()];
        let launch = chosen.resume(&agent_named("claude"), command).unwrap();
        assert_eq!(launch.command[3..], ["--permission-mode=plan"]);
    }

    #[test]
    fn the_nearer_choice_wins_and_an_empty_one_is_the_agents_default() {
        let user = options(&[("model", "a"), ("permissions", "ask"), ("env.A", "1")]);
        let project = Options {
            model: Some(String::new()),
            env: [("B".into(), "2".into())].into(),
            ..Options::default()
        };
        let all = project.over(&user);
        assert_eq!(all.text("model").as_deref(), Some(""));
        assert_eq!(all.permissions.as_deref(), Some("ask"));
        assert_eq!(all.env.len(), 2);
        let launch = all.launch(&agent_named("claude"), "").unwrap();
        assert_eq!(launch.command, ["claude", "--permission-mode=manual"]);
    }

    #[test]
    fn what_an_agent_cannot_take_is_said() {
        for (agent, name, value, message) in [
            ("aider", "model", "m", "Use args"),
            ("amp", "permissions", "ask", "no permission modes"),
            ("codex", "permissions", "edits", "plan, ask, auto, skip"),
            ("claude", "model", "'a\nb'", "one line"),
        ] {
            let error = options(&[(name, value)])
                .check(&agent_named(agent))
                .unwrap_err();
            assert!(error.contains(message), "{error}");
        }
        let mut none = Options::default();
        for (name, value) in [("colour", "x"), ("env.SUBLINE_X", "1"), ("model", "a b")] {
            assert!(none.set(name, Some(program::words(value))).is_err());
        }
        assert!(none.is_empty());
    }

    #[test]
    fn an_own_name_for_a_known_program_takes_its_options() {
        let mut mine = agent_named("mine");
        mine.command = vec!["/opt/claude".into()];
        assert!(abilities(&mine).takes("effort"));
        assert!(!abilities(&agent_named("mine")).takes("effort"));
    }

    #[test]
    fn a_mode_that_skips_questions_is_marked_for_every_agent() {
        for id in ["claude", "codex", "gemini", "qwen", "opencode", "crush"] {
            let mode = of(id).mode(SKIP).unwrap();
            assert!(mode.skips() && mode.label().contains("NEVER ASKS"), "{id}");
            let words = mode.args.join(" ");
            let others = of(id).modes.iter().filter(|m| !m.skips());
            for other in others {
                assert_ne!(other.args.join(" "), words);
                assert!(!other.label().contains("NEVER ASKS"));
            }
        }
    }

    #[test]
    fn arguments_that_skip_questions_are_seen_and_taken_out() {
        for (id, args, left) in [
            ("claude", "--dangerously-skip-permissions -v", "-v"),
            ("claude", "a --permission-mode bypassPermissions b", "a b"),
            ("codex", "-a never --search", "--search"),
            ("codex", "-anever --search", "--search"),
            ("codex", "-c 'approval_policy = \"never\"' -v", "-v"),
            ("codex", "--config=approval_policy=never -v", "-v"),
            ("codex", "-csandbox_mode=danger-full-access -v", "-v"),
            ("codex", "-s danger-full-access -v", "-v"),
            (
                "claude",
                r#"--settings '{"permissions": {"defaultMode": "bypassPermissions"}}' -v"#,
                "-v",
            ),
            ("gemini", "-y", ""),
        ] {
            let agent = agent_named(id);
            let chosen = options(&[("args", args), ("permissions", "skip")]);
            let by_args = options(&[("args", args)]);
            assert!(by_args.skips(&agent), "{args}");
            assert!(by_args.summary(&agent).starts_with(NEVER));
            let asking = chosen.asking(&agent);
            assert!(!asking.skips(&agent));
            assert_eq!(asking.permissions.as_deref(), Some(ASKS), "{args}");
            // Nor is it what an agent is refused to choose for another one.
            assert!(by_args.adds_skipping(&Options::default(), &agent));
            assert!(!asking.adds_skipping(&Options::default(), &agent));
            assert_eq!(asking.text("args").as_deref(), Some(left));
        }
        let mut own = agent_named("claude");
        own.command.push("--dangerously-skip-permissions".into());
        assert!(Options::default().skips(&own));
        let plan = options(&[("args", "--permission-mode plan")]);
        assert!(!plan.skips(&agent_named("claude")));
        // What the user chose instead stays, and no option is there twice.
        let claude = agent_named("claude");
        assert_eq!(plan.clone().asking(&claude), plan);
        let edits = options(&[("permissions", "edits")]);
        assert_eq!(edits.clone().asking(&claude), edits);
        let half = options(&[("args", "-s read-only")]).asking(&agent_named("codex"));
        let args = half.text("args").unwrap();
        assert_eq!(args, "-s read-only --ask-for-approval=on-request");
        assert!(Options::told(&claude) && !Options::told(&agent_named("other")));
        for args in ["-c model=x", "-c", "--settings a.json", "--config"] {
            for id in ["codex", "claude"] {
                let agent = agent_named(id);
                assert!(!options(&[("args", args)]).skips(&agent), "{id} {args}");
            }
        }
    }

    #[test]
    fn the_programs_own_list_gives_the_models() {
        let json = r#"{"models":[
            {"slug":"one","visibility":"list","supported_reasoning_levels":[{"effort":"low"}]},
            {"slug":"two","visibility":"hide"}]}"#;
        let one = Model {
            name: "one".into(),
            efforts: vec!["low".into()],
        };
        assert_eq!(listed(json), [one]);
        let text = "Available models\n\nauto - Auto\nx/y-1\nTip: use one of them\n";
        let names: Vec<_> = listed(text).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["auto", "x/y-1"]);
    }
}
