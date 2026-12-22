//! Create a worktree with the same rules as the form in the window, and keep
//! its links to issues and pull requests.
use super::Command;
use crate::{
    add,
    forge::{links, start},
    projects::Tree,
    sessions::clean,
    tasks::Options,
};
use anyhow::{Result, anyhow, ensure};
use std::{ffi::OsString, path::Path};
use subline_forge::Reference;

pub(super) const COMMAND: Command = Command {
    usage: "slc worktree add BRANCH [--repo FOLDER] [--base REF | --existing] [--path FOLDER]
slc worktree add --from NUMBER|URL [BRANCH] [--repo FOLDER] [--base REF] [--path FOLDER]
slc worktree link NUMBER|URL [--repo FOLDER]
slc worktree links [--repo FOLDER] [--json]
slc worktree unlink NUMBER|URL [--repo FOLDER]",
    notes: "worktree add starts at HEAD by default. Relative paths resolve inside the
source checkout. With no --path the target is a sibling of the main checkout
named PROJECT-BRANCH with slashes replaced by hyphens. Success prints its path.
With --from the name and commits come from an issue or a pull request. An
existing worktree for it is printed instead of made again. Write !12 for a merge
request, and quote #12 in a shell. Links stay on this computer.",
    own_help: false,
    claims: |args| args[0] == "worktree",
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    match args.get(1).and_then(|a| a.to_str()) {
        Some("link" | "links" | "unlink") => return links(&args[1..]),
        Some("add") if args.iter().any(|a| a == "--from") => return from(&args[2..]),
        _ => {}
    }
    let path = parse(&args[1..])?
        .run()
        .map_err(|e| anyhow!(clean(&e.replace('\n', " "))))?;
    println!("{}", path.display());
    Ok(())
}

/// The checkout to work with.
fn checkout(options: &mut Options) -> Result<Tree> {
    let folder = options.take("--repo")?.unwrap_or_else(|| ".".into());
    let (i, mut trees) = super::discover(Path::new(&folder))?;
    let tree = trees.swap_remove(i);
    ensure!(tree.git, "A Git checkout is required");
    Ok(tree)
}

fn links(args: &[OsString]) -> Result<()> {
    let mut options = super::words(args)?;
    let as_json = options.flag("--json");
    let tree = checkout(&mut options)?;
    let root = &tree.root;
    let [op, rest @ ..] = &options.0[..] else {
        return Err(super::invalid());
    };
    let (op, reference) = match (op.as_str(), rest) {
        ("links", []) => {
            let links = links::read(root)?;
            if as_json {
                println!("{}", serde_json::to_string(&links)?);
            }
            for link in links.iter().filter(|_| !as_json) {
                println!("{}  {}  {}", link.label(), link.word(), link.url);
            }
            return Ok(());
        }
        (op @ ("link" | "unlink"), [reference]) if !as_json => (op, reference),
        _ => return Err(super::invalid()),
    };
    let reference = Reference::parse(reference).map_err(anyhow::Error::msg)?;
    if op == "link" {
        let link = links::resolve(root, reference).map_err(anyhow::Error::msg)?;
        let label = link.label();
        let new = links::add(root, link)?;
        println!(
            "{} {label}",
            if new { "Linked" } else { "Already linked to" }
        );
    } else {
        let link = links::find(root, &reference)?;
        links::remove(root, &link)?;
        println!("Removed the link to {}", link.label());
    }
    Ok(())
}

fn from(args: &[OsString]) -> Result<()> {
    let mut options = super::words(args)?;
    let reference = options.take("--from")?.unwrap_or_default();
    let reference = Reference::parse(&reference).map_err(anyhow::Error::msg)?;
    let base = options.take("--base")?;
    let path = options.take("--path")?;
    let tree = checkout(&mut options)?;
    super::no_flags(&options)?;
    ensure!(options.0.len() <= 1, "expected one branch name");
    let error = |e: String| anyhow!(clean(&e.replace('\n', " ")));
    let plan = start::plan(&tree, &reference).map_err(error)?;
    if let Some(open) = &plan.open {
        eprintln!("{} already has a worktree", plan.origin.link.label());
        println!("{}", open.display());
        return Ok(());
    }
    if plan.existing {
        eprintln!("Using the existing branch {}", plan.branch);
    }
    let mut request = add::Request::new(tree);
    plan.fill(&mut request);
    if let Some(name) = options.0.first() {
        request.branch = name.as_str().into();
        request.existing = false;
    }
    if let Some(base) = base {
        ensure!(!request.existing, "The branch exists, so --base has no use");
        request.base = base.as_str().into();
    }
    request.path = path.unwrap_or_default().as_str().into();
    println!("{}", request.run().map_err(error)?.display());
    Ok(())
}

fn parse(args: &[OsString]) -> Result<add::Request> {
    let fail = super::invalid;
    let [op, name, rest @ ..] = args else {
        return Err(fail());
    };
    if op != "add" {
        return Err(fail());
    }
    let mut repo = Path::new(".");
    let mut base = None;
    let mut target = None;
    let mut existing = false;
    let mut options = rest.iter();
    while let Some(arg) = options.next() {
        match arg.to_str() {
            Some("--repo") => repo = Path::new(options.next().ok_or_else(fail)?),
            Some("--existing") if base.is_none() => existing = true,
            Some("--base") if !existing && base.is_none() => {
                base = Some(
                    options
                        .next()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(fail)?,
                )
            }
            Some("--path") if target.is_none() => {
                target = Some(
                    options
                        .next()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(fail)?,
                )
            }
            _ => return Err(fail()),
        }
    }
    let (i, trees) = super::discover(repo)?;
    ensure!(trees[i].git, "A Git checkout is required");
    Ok(add::Request {
        source: trees[i].clone(),
        branch: name.to_str().ok_or_else(fail)?.into(),
        base: base.unwrap_or_default().into(),
        existing,
        path: target.unwrap_or_default().into(),
        origin: None,
    })
}
