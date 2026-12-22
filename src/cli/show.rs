//! Show something in a window that is already open.
use super::Command;
use crate::{
    artifacts,
    channel::{Ask, Target, client},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

pub(super) const COMMAND: Command = Command {
    about: "Show a file, a worktree or an artifact in an open window",
    usage: "slc open PATH[:LINE[:COLUMN]] [--diff] [--focus] [--window WINDOW]
slc open --worktree [FOLDER] | --artifact ID [--focus] [--window WINDOW]",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "open",
    run: |args| run(&args[1..]),
};

const HELP: &str = "Usage: slc open PATH[:LINE[:COLUMN]] [--diff] [--focus] [--window WINDOW]
       slc open --worktree [FOLDER] [--focus] [--window WINDOW]
       slc open --artifact ID [--focus] [--window WINDOW]

Open a file, its changes, a worktree or a saved artifact in the slc window this
session belongs to. The user keeps the keyboard and the tab they are on. The
window says what was opened, and the next one takes the same tab until the user
looks at it. --focus goes there at once. The path must be in a project of the
window. WINDOW is a layout name or a number from slc windows.";

type Place = Option<(u32, Option<u32>)>;

/// A name that exists is meant as it is. Otherwise numbers at its end are a
/// line and a column.
fn split(arg: &OsStr) -> Result<(PathBuf, Place)> {
    let whole = PathBuf::from(arg);
    if whole.symlink_metadata().is_ok() {
        return Ok((whole, None));
    }
    let mut path = arg.as_bytes();
    let mut numbers = vec![];
    while numbers.len() < 2
        && let Some(colon) = path.iter().rposition(|&b| b == b':')
        && let Some(digits) = std::str::from_utf8(&path[colon + 1..]).ok()
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        let number: u32 = digits.parse().context("Line number too large")?;
        ensure!(number > 0, "Lines and columns start at 1");
        numbers.push(number);
        path = &path[..colon];
        if Path::new(OsStr::from_bytes(path))
            .symlink_metadata()
            .is_ok()
        {
            break;
        }
    }
    let place = match numbers[..] {
        [line] => Some((line, None)),
        [column, line] => Some((line, Some(column))),
        _ => None,
    };
    Ok((OsStr::from_bytes(path).into(), place))
}

fn missing(path: &Path) -> String {
    format!("Not found: {}", path.display())
}

/// Free of links. A deleted file still has changes to show.
fn resolve(path: &Path, deleted: bool) -> Result<PathBuf> {
    if !deleted || path.symlink_metadata().is_ok() {
        return path.canonicalize().with_context(|| missing(path));
    }
    let path = std::path::absolute(path)?;
    let mut existing = path.as_path();
    while existing.symlink_metadata().is_err() {
        existing = existing.parent().with_context(|| missing(&path))?;
    }
    let rest = path.strip_prefix(existing)?;
    ensure!(
        rest.components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        missing(&path)
    );
    Ok(existing.canonicalize()?.join(rest))
}

fn run(args: &[OsString]) -> Result<()> {
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let (mut diff, mut focus, mut worktree, mut artifact) = (false, false, false, None);
    let (mut window, mut path) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_bytes() {
            b"--diff" => diff = true,
            b"--focus" => focus = true,
            b"--worktree" => worktree = true,
            b"--artifact" if artifact.is_none() => {
                artifact = Some(artifacts::id(args.next().context(HELP)?)?);
            }
            b"--window" if window.is_none() => {
                window = Some(args.next().and_then(|a| a.to_str()).context(HELP)?);
            }
            b"--" if path.is_none() => path = Some(args.next().context(HELP)?),
            b if !b.starts_with(b"-") && path.is_none() => path = Some(arg),
            _ => bail!(HELP),
        }
    }
    let kinds = usize::from(diff) + usize::from(worktree) + usize::from(artifact.is_some());
    ensure!(kinds < 2 && (artifact.is_none() || path.is_none()), HELP);
    let (target, about) = if let Some(id) = artifact {
        let (active, trees) = super::discover(Path::new("."))?;
        let project = trees[active].project.clone();
        let title = artifacts::library()?.get(&project, id)?.title;
        let target = Target::Artifact {
            project: project.clone().into(),
            id,
            title: title.chars().take(200).collect(),
        };
        (target, project)
    } else if worktree {
        let path = path.map_or(Path::new("."), Path::new);
        let path = path.canonicalize().with_context(|| missing(path))?;
        ensure!(path.is_dir(), "Not a folder: {}", path.display());
        let (active, trees) = super::discover(&path)?;
        let path = trees[active].root.clone();
        (
            Target::Worktree {
                path: path.clone().into(),
            },
            path,
        )
    } else {
        let (path, place) = split(path.context(HELP)?)?;
        let path = resolve(&path, diff)?;
        let target = if diff {
            Target::Diff {
                path: path.clone().into(),
            }
        } else {
            ensure!(
                !path.is_dir(),
                "{} is a folder. Use slc open --worktree for a worktree",
                path.display()
            );
            ensure!(path.is_file(), "Not a regular file: {}", path.display());
            Target::File {
                path: path.clone().into(),
                place,
            }
        };
        (target, path)
    };
    let found = client::windows(Some(&about))?;
    let window = found.choose(window)?;
    println!("{}", client::ask(window.id, &Ask::Show { target, focus })?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_at_the_end_are_a_place_unless_the_name_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("log:12"), "").unwrap();
        let look = |name: &str| split(at(name).as_os_str()).map_err(|e| e.to_string());
        for (name, path, place) in [
            ("log:12", "log:12", None),
            ("log:12:3", "log:12", Some((3, None))),
            ("a b.rs:7:2", "a b.rs", Some((7, Some(2)))),
            ("a.rs:x", "a.rs:x", None),
            ("a.rs:1:2:3", "a.rs:1", Some((2, Some(3)))),
        ] {
            assert_eq!(look(name), Ok((at(path), place)), "{name}");
        }
        assert!(look("a.rs:0").is_err() && look("a.rs:99999999999").is_err());
    }

    #[test]
    fn a_deleted_file_is_resolved_only_for_its_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let gone = root.join("link/old/gone.rs");
        assert!(resolve(&gone, false).is_err());
        assert_eq!(resolve(&gone, true).unwrap(), root.join("real/old/gone.rs"));
        assert!(resolve(&root.join("link/no/../x"), true).is_err());
    }
}
