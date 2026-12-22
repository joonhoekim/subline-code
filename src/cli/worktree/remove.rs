//! `slc worktree remove`.
use super::one_line;
use crate::{
    cli::{project, terminal},
    project_settings::{Script, Stores},
    remove::{self, Choice, Failure, Kind, Progress},
    tasks,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

pub const HELP: &str = "Usage: slc worktree remove FOLDER [OPTIONS]

End the sessions in a linked worktree, run the project's archive command and
remove the folder with Git. The branch stays unless you ask otherwise. The
command first says what would be lost. In a terminal it then asks. Elsewhere
it refuses until each loss has its flag.

  --dry-run              only say what would be lost. Add --json for programs
  --delete-branch        delete the branch too
  --discard-changes      give up uncommitted and untracked files
  --discard-commits      give up commits on no remote and no other branch
  --discard-submodules   give up what only its submodules have
  --discard-ignored      give up ignored files such as .env that differ from
                         the main checkout
  --end-sessions         end the sessions running there
  --abandon-tasks        leave its open slc tasks without a worktree
  --delete-leftover      delete files Git left behind in an earlier removal
  --skip-archive         leave out the archive command
  --approve-archive TEXT approve the archive command in .slc.toml. TEXT must
                         repeat it exactly. This is the user's decision.

An interrupted removal continues when you run the command again.";

const FLAGS: [Kind; 7] = [
    Kind::Changes,
    Kind::Commits,
    Kind::Submodules,
    Kind::Ignored,
    Kind::Sessions,
    Kind::Tasks,
    Kind::Leftover,
];

pub fn run(args: &[OsString]) -> Result<()> {
    let mut folder = None;
    let mut allowed = vec![];
    let (mut dry, mut json, mut delete_branch, mut skip_archive) = (false, false, false, false);
    let mut approval = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--dry-run") => dry = true,
            Some("--json") => json = true,
            Some("--delete-branch") => delete_branch = true,
            Some("--skip-archive") => skip_archive = true,
            Some(name @ "--approve-archive") => approval = Some(super::value(name, &mut args)?),
            Some(name) if name.starts_with('-') => {
                let kind = FLAGS.into_iter().find(|k| k.flag() == name);
                allowed.push(kind.with_context(|| {
                    format!("Unexpected {name}. See slc worktree remove --help")
                })?);
            }
            _ => ensure!(folder.replace(arg).is_none(), "Name one folder"),
        }
    }
    ensure!(!json || dry, "--json goes with --dry-run");
    let folder = folder.context("Name the worktree's folder")?;
    let root = std::path::absolute(folder)?;
    // Resolved by its text, so that a link in it is still seen and refused.
    let mut path = PathBuf::new();
    for part in root.components() {
        match part {
            Component::ParentDir => drop(path.pop()),
            Component::CurDir => {}
            part => path.push(part),
        }
    }
    let root = path;
    let state = tasks::state_dir()?;
    let stores = Stores::user();
    let here = Path::new(".").canonicalize()?;
    // The project is known only after a look, and its settings affect one.
    let project = super::checkout(&root).or_else(|_| super::checkout(&here));
    let project = project.map_or(here, |tree| tree.project);
    let settings = stores.load(&project);
    let report = remove::look(&root, Some(&project), &settings, &state).map_err(one_line)?;
    delete_branch |= report.resumed_branch;
    if json {
        println!("{:#}", report.json(delete_branch));
        return Ok(());
    }
    let losses = report.losses(delete_branch);
    let mut lines = report.lines(delete_branch);
    if lines.is_empty() {
        lines.push("Nothing is lost.".into());
    }
    lines.extend(report.notes(delete_branch));
    if dry {
        println!("{}", lines.join("\n"));
        return Ok(());
    }
    for line in &lines {
        eprintln!("{line}");
    }
    ensure!(
        !report.own,
        "This command runs in a session in that worktree. Run it from another one"
    );
    let missing: Vec<_> = losses
        .iter()
        .filter(|l| !allowed.contains(&l.kind))
        .collect();
    if !missing.is_empty() {
        if terminal::present() {
            let titles: Vec<_> = missing.iter().map(|l| l.title.to_lowercase()).collect();
            let question = format!("Lose {}?", titles.join(", "));
            ensure!(terminal::agrees(&question)?, "Nothing was removed");
        } else {
            let flags: Vec<_> = missing.iter().map(|l| l.kind.flag()).collect();
            bail!("Nothing was removed. To go ahead, add {}", flags.join(" "));
        }
    }
    let mut choice = Choice {
        delete_branch,
        archive: None,
        inherit: true,
    };
    let mut settings = settings;
    if !skip_archive && !report.leftover && !report.missing {
        choice.archive = match settings.script("archive") {
            Script::None => None,
            Script::Ready(text) => Some(text),
            Script::Unapproved(text) => {
                project::settle(&stores, &project, "archive", &text, approval).map_err(|e| {
                    anyhow!("Nothing was removed. {e}. Leave it out with --skip-archive")
                })?;
                settings = stores.load(&project);
                Some(text)
            }
        };
    }
    let result = remove::run(&report, &choice, &settings, &state, &Progress::default());
    match result {
        Ok(notes) => {
            for note in notes {
                eprintln!("slc: {}", one_line(note));
            }
            println!("{}", root.display());
            Ok(())
        }
        Err(Failure::Changed(what)) => bail!("{what}. Run the command again to see it"),
        Err(Failure::Archive(e)) => bail!(
            "The archive command failed, and the worktree is still there. {e}. \
             Leave it out with --skip-archive"
        ),
        Err(Failure::Other(e)) => Err(one_line(e)),
    }
}
