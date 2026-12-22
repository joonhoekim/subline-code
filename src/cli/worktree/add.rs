//! `slc worktree add`.
use super::{checkout, one_line, value};
use crate::{
    add::{Prepared, Request},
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

pub const HELP: &str = "Usage: slc worktree add BRANCH [OPTIONS]

Create a worktree and print its path. The project's settings choose where the
branch starts, the folder and the ignored files to copy.
See slc project settings list.

  --repo FOLDER          a checkout of the project, by default the current one
  --base REF             start the new branch here
  --existing             check out an existing local branch
  --path FOLDER          put the worktree here, relative to the source checkout
  --copy-all             copy ignored files beyond the project's limit
  --no-copy              copy no ignored files";

pub fn run(args: &[OsString]) -> Result<()> {
    let (request, copy) = parse(args)?;
    let mut prepared = request.prepare().map_err(one_line)?;
    for problem in prepared.problems() {
        eprintln!("slc: {}", one_line(problem));
    }
    answer(&mut prepared, copy)?;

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
    if let Some(failure) = created.failure {
        bail!("The worktree was created. {}", one_line(failure));
    }
    Ok(())
}

fn answer(prepared: &mut Prepared, given: Option<bool>) -> Result<()> {
    if let Some(question) = prepared.copy_question() {
        let copy = match given {
            Some(copy) => copy,
            None if terminal::present() => terminal::agrees(&question)?,
            None => bail!(
                "{question} This is over the project's limit, and nothing was created. \
                 Use --copy-all or --no-copy"
            ),
        };
        prepared.answer_copy(copy);
    } else if given == Some(false) {
        prepared.answer_copy(false);
    }
    Ok(())
}

fn parse(args: &[OsString]) -> Result<(Request, Option<bool>)> {
    let Some((branch, options)) = args.split_first() else {
        bail!("Name a branch. See slc worktree add --help");
    };
    let mut repo = Path::new(".");
    let (mut base, mut target) = ("", "");
    let mut existing = false;
    let mut copy = None;
    let mut options = options.iter();
    while let Some(arg) = options.next() {
        let name = arg.to_str().unwrap_or_default();
        match name {
            "--repo" => repo = Path::new(options.next().context("--repo needs a folder")?),
            "--existing" => existing = true,
            "--base" => base = value(name, &mut options)?,
            "--path" => target = value(name, &mut options)?,
            "--copy-all" => copy = Some(true),
            "--no-copy" => copy = Some(false),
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
    let mut request = Request::new(checkout(repo)?, Stores::user());
    request.branch = branch
        .to_str()
        .context("Expected a UTF-8 branch name")?
        .into();
    request.base = base.into();
    request.existing = existing;
    request.path = target.into();
    Ok((request, copy))
}
