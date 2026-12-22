//! `slc worktree add`.
use super::{checkout, one_line, value};
use crate::{
    add::{Prepared, Program, Request},
    cli::terminal,
    include::Progress,
    project_settings::Stores,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};

pub const HELP: &str = "Usage: slc worktree add BRANCH [OPTIONS] [-- PROGRAM ARGS]

Create a worktree and print its path. The project's settings choose where the
branch starts, the folder, the ignored files to copy and the setup command.
See slc project settings list.

  --repo FOLDER          a checkout of the project, by default the current one
  --base REF             start the new branch here
  --existing             check out an existing local branch
  --path FOLDER          put the worktree here, relative to the source checkout
  -- PROGRAM ARGS        start a program in it
  --no-setup             leave out the setup command
  --approve-setup TEXT   approve the setup command in .slc.toml. TEXT must
                         repeat it exactly. This is the user's decision.
  --approve-env TEXT     the same for its variables, one NAME=value on a line
  --copy-all             copy ignored files beyond the project's limit
  --no-copy              copy no ignored files

A setup command runs in its own session, and so does the program. Both are
named on standard error. By default the program waits for the setup command.";

#[derive(Default)]
struct Answers {
    no_setup: bool,
    setup: Option<String>,
    env: Option<String>,
    copy: Option<bool>,
}

pub fn run(args: &[OsString]) -> Result<()> {
    let (request, answers) = parse(args)?;
    let mut prepared = request.prepare().map_err(one_line)?;
    for problem in prepared.problems() {
        eprintln!("slc: {}", one_line(problem));
    }
    answer(&mut prepared, answers)?;

    let progress = Arc::new(Progress::default());
    let plan = prepared.copy_plan().clone();
    let (tx, rx) = mpsc::channel();
    let shared = progress.clone();
    std::thread::spawn(move || tx.send(prepared.run(&shared)));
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
    let Some((branch, options)) = options.split_first() else {
        bail!("Name a branch. See slc worktree add --help");
    };
    let mut repo = Path::new(".");
    let (mut base, mut target) = ("", "");
    let mut existing = false;
    let mut answers = Answers::default();
    let mut options = options.iter();
    while let Some(arg) = options.next() {
        let name = arg.to_str().unwrap_or_default();
        match name {
            "--repo" => repo = Path::new(options.next().context("--repo needs a folder")?),
            "--existing" => existing = true,
            "--base" => base = value(name, &mut options)?,
            "--path" => target = value(name, &mut options)?,
            "--no-setup" => answers.no_setup = true,
            "--approve-setup" => answers.setup = Some(value(name, &mut options)?.into()),
            "--approve-env" => answers.env = Some(value(name, &mut options)?.into()),
            "--copy-all" => answers.copy = Some(true),
            "--no-copy" => answers.copy = Some(false),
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
    let program = match command {
        [_, words @ ..] => {
            ensure!(!words.is_empty(), "Name a program after --");
            let words = words.iter().map(|w| w.to_str().map(str::to_owned));
            let words = words.collect::<Option<Vec<_>>>();
            Program::Command(words.context("Expected UTF-8 program arguments")?)
        }
        [] => Program::None,
    };
    let mut request = Request::new(checkout(repo)?, Stores::user());
    request.branch = branch
        .to_str()
        .context("Expected a UTF-8 branch name")?
        .into();
    request.base = base.into();
    request.existing = existing;
    request.path = target.into();
    request.program = program;
    Ok((request, answers))
}
