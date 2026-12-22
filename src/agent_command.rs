//! How to start an agent by name with a first instruction. The instruction is
//! an argument of the program, so nothing is typed into a session.
use std::{env, os::unix::fs::PermissionsExt, path::Path};

/// The system refuses a longer argument.
const LIMIT: usize = 100 * 1024;

struct Known {
    /// Also the program on PATH.
    name: &'static str,
    /// The option that takes the instruction. None for a plain argument.
    option: Option<&'static str>,
}

const KNOWN: &[Known] = &[
    Known {
        name: "claude",
        option: None,
    },
    Known {
        name: "codex",
        option: None,
    },
    Known {
        name: "gemini",
        option: Some("--prompt-interactive"),
    },
    Known {
        name: "opencode",
        option: Some("--prompt"),
    },
];

fn on_path(program: &str) -> bool {
    let runs = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| runs(&dir.join(program))))
}

/// The agents this machine can start.
pub fn installed() -> Vec<&'static str> {
    let names = KNOWN.iter().map(|k| k.name);
    names.filter(|name| on_path(name)).collect()
}

pub fn names() -> String {
    let names: Vec<_> = KNOWN.iter().map(|k| k.name).collect();
    names.join(", ")
}

fn find(name: &str) -> Result<&'static Known, String> {
    let known = KNOWN.iter().find(|k| k.name == name);
    known.ok_or_else(|| format!("Unknown agent {name:?}. Use one of {}", names()))
}

/// Whether the agent could start with this instruction once it is installed.
pub fn check(name: &str, prompt: &str) -> Result<(), String> {
    arguments(find(name)?, prompt).map(drop)
}

pub fn command(name: &str, prompt: &str) -> Result<Vec<String>, String> {
    let known = find(name)?;
    if !on_path(known.name) {
        return Err(format!("{name} is not on PATH"));
    }
    arguments(known, prompt)
}

fn arguments(known: &Known, prompt: &str) -> Result<Vec<String>, String> {
    let prompt = prompt.trim();
    if prompt.len() > LIMIT || prompt.contains('\0') {
        return Err("Use an instruction of up to 100 KB of text".into());
    }
    let mut command = vec![known.name.to_owned()];
    if prompt.is_empty() {
        return Ok(command);
    }
    match known.option {
        // Joined, so that a leading hyphen is not read as another option.
        Some(option) => command.push(format!("{option}={prompt}")),
        None => {
            if prompt.starts_with('-') {
                command.push("--".into());
            }
            command.push(prompt.into());
        }
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instruction_is_one_argument_whatever_it_starts_with() {
        let words = |known, prompt| arguments(&KNOWN[known], prompt).unwrap();
        assert_eq!(words(0, " \n"), ["claude"]);
        assert_eq!(words(1, "fix\nit "), ["codex", "fix\nit"]);
        assert_eq!(words(0, "--help"), ["claude", "--", "--help"]);
        assert_eq!(words(2, "-x"), ["gemini", "--prompt-interactive=-x"]);
        assert!(arguments(&KNOWN[0], &"x".repeat(LIMIT + 1)).is_err());
        assert!(command("nobody", "").unwrap_err().contains("claude"));
    }
}
