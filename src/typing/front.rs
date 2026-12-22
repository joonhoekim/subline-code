//! The last look at who reads what is typed. The session daemon names a program
//! by what its session was started with, and a wrapper of that name can go on as
//! a shell after its agent.
use crate::ports::Process;

/// Whether an interactive shell is in front in the session of this program. It
/// is always the leader of the process group in front. False when the system
/// does not tell.
pub(super) fn shell_reads(program: u32) -> bool {
    let front = Process::front(program).and_then(Process::arguments);
    front.is_some_and(|args| interactive(&args))
}

/// Whether these arguments start a shell that reads commands from its terminal,
/// not one that runs a script or a command.
fn interactive(args: &[String]) -> bool {
    const SHELLS: [&str; 13] = [
        "sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "ash", "tcsh", "csh", "nu", "elvish",
        "pwsh",
    ];
    /// Their values follow as an argument of their own.
    const VALUES: [&str; 10] = [
        "--rcfile",
        "--init-file",
        "--init-command",
        "--config",
        "--env-config",
        "-C",
        "-o",
        "+o",
        "-O",
        "+O",
    ];
    let Some((program, args)) = args.split_first() else {
        return false;
    };
    // A login shell has a dash in front of its name.
    let name = program.rsplit('/').next().unwrap_or_default();
    if !SHELLS.contains(&name.trim_start_matches('-')) {
        return false;
    }
    let mut args = args.iter().map(String::as_str);
    let mut command = false;
    while let Some(arg) = args.next() {
        let short = arg.starts_with('-') && !arg.starts_with("--");
        if VALUES.contains(&arg) {
            args.next();
        } else if arg == "--interactive" || short && arg.contains('i') {
            return true;
        } else if arg == "--command" || short && arg.contains('c') {
            command = true;
        } else if !arg.starts_with(['-', '+']) {
            // What follows belongs to the script or the command.
            return false;
        }
    }
    !command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_at_its_prompt_is_told_from_one_that_runs_something() {
        let shell = |line: &str| {
            let args: Vec<_> = line.split(' ').map(str::to_owned).collect();
            interactive(&args)
        };
        for line in [
            "bash",
            "-zsh",
            "/run/current-system/sw/bin/bash --norc -i",
            "bash --rcfile /run/rc",
            "zsh -l -o vi",
            "fish -C greet",
            "sh -ic hello",
        ] {
            assert!(shell(line), "{line}");
        }
        for line in [
            "claude",
            "node /bin/claude -i",
            "/bin/sh /home/me/claude",
            "bash -e script.sh -i",
            "sh -c claude; read",
            "bash --norc -c claude",
        ] {
            assert!(!shell(line), "{line}");
        }
        assert!(!interactive(&[]));
    }
}
