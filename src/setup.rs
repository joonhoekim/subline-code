//! Run a project's setup command in a session the user can open. The session
//! is a plain shell script, so it needs no workbench: it shows the command,
//! offers another try when it fails, and then becomes the agent or a shell.
use crate::{
    project_settings::Settings,
    projects::Tree,
    sessions::{self, Start},
};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

pub const MISSING: &str = "No setup command. Add one with P";
pub const UNAPPROVED: &str = "The setup command waits for your approval. Read it with P";

/// What the session does once the command succeeded.
#[derive(Clone, Debug, PartialEq)]
pub enum After {
    Shell,
    Close,
    Run(Vec<String>),
}

// $1 is the command, $2 says what follows, $3 is "shell" to keep the session
// after success, and the rest is a program to become.
// Ctrl+C ends the command but not this script. A trap that does something is
// reset in the programs it starts.
const SCRIPT: &str = r#"text=$1 next=$2 end=$3
shift 3
tell() {
  [ -n "$SUBLINE_TERMINAL_ID" ] && command -v subline-terminal >/dev/null 2>&1 && subline-terminal status "$@" >/dev/null 2>&1
}
trap : INT
while :; do
  printf 'Setup in %s\n\n%s\n\n' "$SLC_WORKTREE" "$text"
  tell busy Setup
  sh -ec "$text"
  code=$?
  [ "$code" -eq 0 ] && break
  tell error "Setup failed with exit code $code"
  printf '\nSetup failed with exit code %s.\n' "$code"
  while :; do
    printf 'Type r to run it again, c to %s, or q to close: ' "$next"
    read -r answer || exit "$code"
    case $answer in
      r) break ;;
      c) break 2 ;;
      q) exit "$code" ;;
    esac
  done
done
tell clear
trap - INT
unset SLC_MAIN_CHECKOUT SLC_WORKTREE SLC_BRANCH
[ "$code" -eq 0 ] && printf '\nSetup finished.\n'
[ $# -gt 0 ] && exec "$@"
[ "$code" -eq 0 ] && [ "$end" != shell ] && exit 0
exec "${SHELL:-/bin/sh}"
"#;

fn command(text: &str, after: &After) -> Vec<String> {
    // After a failure there is always a way to look around.
    let (next, end, program) = match after {
        After::Shell => ("open a shell".to_owned(), "shell", &[][..]),
        After::Close => ("open a shell".to_owned(), "close", &[][..]),
        After::Run(command) => (format!("start {}", program(command)), "", &command[..]),
    };
    let mut words = vec!["/bin/sh".to_owned(), "-c".into(), SCRIPT.into()];
    words.extend(["slc-setup".into(), text.into(), next, end.into()]);
    words.extend_from_slice(program);
    words
}

/// Run the command here, on this terminal, for a program that starts after it.
pub fn run_here(tree: &Tree, text: &str) -> std::io::Result<std::process::ExitStatus> {
    println!("Setup in {}\n\n{text}\n", tree.root.display());
    let variables = variables(tree);
    let variables = variables.iter().filter_map(|v| {
        let at = v.iter().position(|b| *b == b'=')?;
        Some((OsStr::from_bytes(&v[..at]), OsStr::from_bytes(&v[at + 1..])))
    });
    std::process::Command::new("/bin/sh")
        .args(["-ec", text])
        .current_dir(&tree.root)
        .env_remove("SUBLINE_CODE_TICKET")
        .envs(variables)
        .status()
}

fn program(command: &[String]) -> &str {
    let first = command.first().map_or("", String::as_str);
    first.rsplit('/').next().unwrap_or(first)
}

/// What a setup or archive command can read about its worktree.
pub fn variables(tree: &Tree) -> Vec<Vec<u8>> {
    let var = |name: &str, value: &OsStr| {
        let mut var = format!("{name}=").into_bytes();
        var.extend(value.as_bytes());
        var
    };
    vec![
        var("SLC_MAIN_CHECKOUT", tree.project.as_os_str()),
        var("SLC_WORKTREE", tree.root.as_os_str()),
        var("SLC_BRANCH", OsStr::new(&tree.branch)),
    ]
}

/// Start the setup session. Its number is also the agent's when that waits.
pub fn start(tree: &Tree, settings: &Settings, text: &str, after: &After) -> Result<u64, String> {
    let mut vars = settings.environment();
    vars.extend(variables(tree));
    let name = match after {
        After::Run(command) => program(command).to_owned(),
        _ => format!("setup-{}", tree.branch.replace('/', "-")),
    };
    session(
        &tree.root,
        Start {
            name: Some(name),
            command: command(text, after),
            vars: &vars,
        },
    )
}

/// Start a program, or the user's shell without one, with the project's
/// variables.
pub fn program_in(root: &Path, settings: &Settings, command: Vec<String>) -> Result<u64, String> {
    session(
        root,
        Start {
            name: command.first().map(|_| program(&command).to_owned()),
            command,
            vars: &settings.environment(),
        },
    )
}

fn session(root: &Path, start: Start) -> Result<u64, String> {
    sessions::start(root, start).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    fn run(text: &str, after: &After, keys: &str) -> (Option<i32>, String) {
        let temp = tempfile::tempdir().unwrap();
        let words = command(text, after);
        let mut child = Command::new(&words[0])
            .args(&words[1..])
            .current_dir(temp.path())
            .env("SLC_WORKTREE", temp.path())
            .env("SHELL", "/bin/echo")
            // Reports go to nobody.
            .env("SUBLINE_TERMINAL_SOCKET", temp.path().join("none"))
            .env_remove("SUBLINE_TERMINAL_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // It may have ended without reading.
        let _ = child.stdin.take().unwrap().write_all(keys.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        (output.status.code(), text)
    }

    #[test]
    fn an_agent_starts_after_success_without_the_setup_variables() {
        let agent = [
            "sh",
            "-c",
            "echo \"[$1:${SLC_WORKTREE-unset}]\"",
            "x",
            "a b",
        ];
        let after = After::Run(agent.map(str::to_owned).into());
        let (code, text) = run("test -n \"$SLC_WORKTREE\"\necho \"it's done\"", &after, "");
        assert_eq!(code, Some(0));
        assert!(text.contains("it's done") && text.contains("Setup finished"));
        assert!(text.ends_with("[a b:unset]\n"), "{text}");
    }

    #[test]
    fn a_failure_stops_at_its_line_and_waits_for_a_choice() {
        let text = "echo try >> log\nwc -l < log\ntest $(wc -l < log) -eq 2\necho never-first";
        let (code, out) = run(text, &After::Close, "x\nr\n");
        assert_eq!(code, Some(0));
        assert_eq!(out.matches("failed with exit code 1").count(), 1, "{out}");
        assert_eq!(out.matches("Type r").count(), 2);
        let agent = After::Run(vec!["echo".into(), "started".into()]);
        let (code, out) = run("exit 7", &agent, "q\n");
        assert_eq!(code, Some(7));
        assert!(
            out.contains("c to start echo") && !out.contains("started"),
            "{out}"
        );
        let (_, out) = run("false", &agent, "c\n");
        assert!(
            out.ends_with("started\n") && !out.contains("finished"),
            "{out}"
        );
        assert_eq!(run("false", &After::Close, "").0, Some(1));
        // The stand-in for a shell prints an empty line.
        assert!(run("false", &After::Close, "c\n").1.ends_with("close: \n"));
        assert!(run("true", &After::Shell, "").1.ends_with("finished.\n\n"));
    }
}
