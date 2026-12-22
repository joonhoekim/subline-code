//! `slc worktree link`, `links` and `unlink`.
use super::checkout;
use crate::{
    cli::{invalid, words},
    forge::links,
    tasks::Options,
};
use anyhow::{Error, Result};
use std::{ffi::OsString, path::PathBuf};
use subline_forge::Reference;

pub const HELP: &str = "Usage: slc worktree link NUMBER|URL [--repo FOLDER]
       slc worktree links [--repo FOLDER] [--json]
       slc worktree unlink NUMBER|URL [--repo FOLDER]

Keep the issues and pull requests a worktree is for. Links stay on this
computer and disappear with the worktree. Storing one needs no network. Write
!12 for a merge request, and quote #12 in a shell.";

/// The checkout to work with, and the words that are left.
fn open(args: &[OsString]) -> Result<(PathBuf, Options)> {
    let mut options = words(args)?;
    let folder = options.take("--repo")?.unwrap_or_else(|| ".".into());
    Ok((checkout(folder.as_ref())?.root, options))
}

fn reference(options: &Options) -> Result<Reference> {
    match &options.0[..] {
        [text] => Reference::parse(text).map_err(Error::msg),
        _ => Err(invalid()),
    }
}

pub fn list(args: &[OsString]) -> Result<()> {
    let (root, mut options) = open(args)?;
    let as_json = options.flag("--json");
    if !options.0.is_empty() {
        return Err(invalid());
    }
    let links = links::read(&root)?;
    if as_json {
        println!("{}", serde_json::to_string(&links)?);
        return Ok(());
    }
    for link in links {
        println!("{}  {}  {}", link.label(), link.word(), link.url);
    }
    Ok(())
}

pub fn link(args: &[OsString]) -> Result<()> {
    let (root, options) = open(args)?;
    let link = links::resolve(&root, reference(&options)?).map_err(Error::msg)?;
    let label = link.label();
    let new = links::add(&root, link)?;
    println!(
        "{} {label}",
        if new { "Linked" } else { "Already linked to" }
    );
    Ok(())
}

pub fn unlink(args: &[OsString]) -> Result<()> {
    let (root, options) = open(args)?;
    let link = links::find(&root, &reference(&options)?)?;
    links::remove(&root, &link)?;
    println!("Removed the link to {}", link.label());
    Ok(())
}
