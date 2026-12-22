//! `slc worktree add`.
use super::{checkout, one_line, value};
use crate::{
    add::{Created, Prepared, Program, Request},
    agents::catalog,
    cli::terminal,
    forge::start,
    include::Progress,
    project_settings::Stores,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal, Read},
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};
use subline_forge::Reference;

pub const HELP: &str = "Usage: slc worktree add BRANCH [OPTIONS] [-- PROGRAM ARGS]
       slc worktree add --from NUMBER|URL [BRANCH] [OPTIONS] [-- PROGRAM ARGS]

Create a worktree and print its path. The project's settings choose where the
branch starts, the folder, the ignored files to copy and the setup command.
See slc project settings list.

  --repo FOLDER          a checkout of the project, by default the current one
  --from NUMBER|URL      create it for an issue or a pull request and link it.
                         A worktree for it that exists is printed instead.
                         Write !12 for a merge request, and quote #12
  --base REF             start the new branch here
  --existing             check out an existing local branch
  --path FOLDER          put the worktree here, relative to the source checkout
  --agent NAME           start an agent in it: claude, codex, gemini, opencode
  --prompt TEXT          the agent's first instruction
  --prompt-file FILE     read the instruction from a file, or - for stdin
  -- PROGRAM ARGS        start any other program in it
  --no-setup             leave out the setup command
  --approve-setup TEXT   approve the setup command in .slc.toml. TEXT must
                         repeat it exactly. This is the user's decision.
  --approve-env TEXT     the same for its variables, one NAME=value on a line
  --copy-all             copy ignored files beyond the project's limit
  --no-copy              copy no ignored files

A setup command runs in its own session, and so does the program. Both are
named on standard error. By default the program waits for the setup command.
For a pull request from a fork the ignored files and the setup command are
left out, also with --copy-all. See slc worktree setup.";

/// What the command line decides ahead of the questions.
#[derive(Default)]
pub struct Answers {
    pub no_setup: bool,
    pub setup: Option<String>,
    pub env: Option<String>,
    pub copy: Option<bool>,
}

pub fn run(args: &[OsString]) -> Result<()> {
    let (request, answers) = parse(args)?;
    if let (Some(open), Program::None) = (&request.open, &request.program) {
        println!("{}", open.display());
        return Ok(());
    }
    let created = create(request, answers)?;
    println!("{}", created.path.display());
    for note in &created.notes {
        eprintln!("slc: {}", one_line(note));
    }
    if let Some(id) = created.setup {
        eprintln!("slc: Setup runs in session #{id}");
    }
    if let Some(id) = created.session {
        eprintln!("slc: Started session #{id}");
    }
    if let Some(failure) = created.failure {
        bail!("The worktree was created. {}", one_line(failure));
    }
    Ok(())
}

/// Ask what is open, then create it and show how far the copy is.
pub fn create(request: Request, answers: Answers) -> Result<Created> {
    let mut prepared = request.prepare().map_err(one_line)?;
    for problem in prepared.problems() {
        eprintln!("slc: {}", one_line(problem));
    }
    answer(&mut prepared, answers)?;

    let progress = Arc::new(Progress::default());
    let plan = prepared.copy_plan().clone();
    let (tx, rx) = mpsc::channel();
    let shared = progress.clone();
    std::thread::spawn(move || {
        // Nobody waits for it after an interruption.
        let _ = tx.send(prepared.run(&shared));
    });
    let shows = io::stderr().is_terminal();
    let mut shown = false;
    let created = loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(result) => break result.map_err(one_line)?,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(text) = progress.text(&plan).filter(|_| shows) {
                    eprint!("\r\x1b[K{text}");
                    shown = true;
                }
            }
            Err(_) => bail!("Creation interrupted. Check slc context"),
        }
    };
    if shown {
        eprintln!();
    }
    Ok(created)
}

fn answer(prepared: &mut Prepared, answers: Answers) -> Result<()> {
    if answers.no_setup {
        prepared.answer("setup", None);
    }
    while let Some((key, text)) = prepared.approval() {
        let given = match key {
            "setup" => &answers.setup,
            _ => &answers.env,
        };
        if let Some(given) = given {
            ensure!(
                *given == text,
                "--approve-{key} does not match .slc.toml. Read it with slc project settings get {key}"
            );
            prepared.answer(key, Some(text));
            continue;
        }
        let what = match key {
            "setup" => "wants to run this setup command",
            _ => "wants to set these variables in the project's sessions",
        };
        if terminal::present() {
            eprintln!("The repository's .slc.toml {what}:\n");
            terminal::quote(&text);
            eprintln!();
            let approved = terminal::agrees("Approve this text?")?;
            prepared.answer(key, approved.then_some(text));
        } else if key == "setup" {
            eprintln!("The repository's .slc.toml {what}:\n");
            terminal::quote(&text);
            bail!(
                "The user has not approved it, and nothing was created. They can approve it with \
                 slc project settings approve setup in a terminal. Leave it out with --no-setup"
            );
        } else {
            prepared.answer(key, None);
        }
    }
    if let Some(question) = prepared.copy_question() {
        let copy = match answers.copy {
            Some(copy) => copy,
            None if terminal::present() => terminal::agrees(&question)?,
            None => bail!(
                "{question} This is over the project's limit, and nothing was created. \
                 Use --copy-all or --no-copy"
            ),
        };
        prepared.answer_copy(copy);
    } else if answers.copy == Some(false) {
        prepared.answer_copy(false);
    }
    Ok(())
}

fn parse(args: &[OsString]) -> Result<(Request, Answers)> {
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let (options, command) = args.split_at(end);
    let (mut branch, mut from) = (None, None);
    let mut repo = Path::new(".");
    let (mut base, mut target) = ("", "");
    let mut existing = false;
    let (mut agent, mut prompt) = (None, None);
    let mut answers = Answers::default();
    let mut options = options.iter();
    while let Some(arg) = options.next() {
        let name = arg.to_str().unwrap_or_default();
        match name {
            "--repo" => repo = Path::new(options.next().context("--repo needs a folder")?),
            "--from" => from = Some(value(name, &mut options)?),
            "--existing" => existing = true,
            "--base" => base = value(name, &mut options)?,
            "--path" => target = value(name, &mut options)?,
            "--agent" => agent = Some(value(name, &mut options)?),
            "--prompt" | "--prompt-file" => {
                ensure!(prompt.is_none(), "Give one instruction");
                let given = value(name, &mut options)?;
                prompt = Some(if name == "--prompt" {
                    given.to_owned()
                } else {
                    read(given)?
                });
            }
            "--no-setup" => answers.no_setup = true,
            "--approve-setup" => answers.setup = Some(value(name, &mut options)?.into()),
            "--approve-env" => answers.env = Some(value(name, &mut options)?.into()),
            "--copy-all" => answers.copy = Some(true),
            "--no-copy" => answers.copy = Some(false),
            _ if branch.is_none() && !arg.as_encoded_bytes().starts_with(b"-") => {
                branch = Some(arg.to_str().context("Expected a UTF-8 branch name")?);
            }
            _ => bail!(
                "Unexpected {:?}. See slc worktree add --help",
                arg.to_string_lossy()
            ),
        }
    }
    ensure!(
        !existing || base.is_empty(),
        "Choose either --base or --existing"
    );
    let program = match (agent, command) {
        (None, [_, words @ ..]) => {
            ensure!(!words.is_empty(), "Name a program after --");
            ensure!(
                prompt.is_none(),
                "--prompt goes with --agent. Put it in the program's own arguments"
            );
            let words = words.iter().map(|w| w.to_str().map(str::to_owned));
            let words = words.collect::<Option<Vec<_>>>();
            Program::Command(words.context("Expected UTF-8 program arguments")?)
        }
        (Some(_), [_, ..]) => bail!("Choose either --agent or -- PROGRAM"),
        (None, []) => {
            ensure!(
                prompt.is_none(),
                "--prompt goes with --agent: {}",
                catalog::names()
            );
            Program::None
        }
        (Some(name), []) => Program::Agent {
            name: name.into(),
            prompt: prompt.unwrap_or_default(),
        },
    };
    let mut request = Request::new(checkout(repo)?, Stores::user());
    request.path = target.into();
    request.program = program;
    if let Some(from) = from {
        ensure!(!existing, "--from finds an existing branch itself");
        look_up(&mut request, from)?;
        if request.open.is_some() {
            return Ok((request, answers));
        }
    } else {
        ensure!(
            branch.is_some(),
            "Name a branch. See slc worktree add --help"
        );
        request.existing = existing;
    }
    if let Some(branch) = branch {
        request.branch = branch.into();
        request.existing = existing;
    }
    if !base.is_empty() {
        ensure!(!request.existing, "The branch exists, so --base has no use");
        request.base = base.into();
    }
    Ok((request, answers))
}

/// Fill in what an issue or a pull request decides.
fn look_up(request: &mut Request, from: &str) -> Result<()> {
    let reference = Reference::parse(from).map_err(anyhow::Error::msg)?;
    let plan = start::plan(&request.source, &reference).map_err(one_line)?;
    if let Some(open) = &plan.open {
        eprintln!("{} already has a worktree", plan.origin.link.label());
        request.open = Some(open.clone());
    } else if plan.existing {
        eprintln!("Using the existing branch {}", plan.branch);
    }
    plan.fill(request);
    Ok(())
}

/// An instruction from a file, or `-` for standard input.
pub fn read(path: &str) -> Result<String> {
    // More than an argument can hold.
    const LIMIT: usize = 200_000;
    let mut bytes = vec![];
    let result = if path == "-" {
        io::stdin().take(LIMIT as u64).read_to_end(&mut bytes)
    } else {
        File::open(path).and_then(|f| f.take(LIMIT as u64).read_to_end(&mut bytes))
    };
    result.with_context(|| format!("Cannot read {path}"))?;
    // Before the text is looked at, as the cut can go through a character.
    ensure!(bytes.len() < LIMIT, "{path} is longer than {LIMIT} bytes");
    let text = String::from_utf8(bytes)
        .ok()
        .with_context(|| format!("{path} is not UTF-8 text"))?;
    ensure!(!text.trim().is_empty(), "{path} is empty");
    Ok(text)
}
