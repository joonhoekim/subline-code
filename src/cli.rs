use crate::{
    add,
    projects::{self, Tree},
    registry,
    sessions::clean,
};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
};

const USAGE: &str = "Usage: slc [--window] [FOLDER ...]
       slc --isolated [FOLDER ...]
       slc project add FOLDER
       slc project scan FOLDER
       slc project add --recursive FOLDER
       slc project remove FOLDER
       slc project list
       slc context [FOLDER]
       slc usage claude
       slc task --help
       slc worktree add BRANCH [--repo FOLDER] [--base REF | --existing] [--path FOLDER]

Folders join the shared project list. With no folder, reopen that list.
If empty, slc adds the current directory unless it is home or --window
was given. --isolated uses only the supplied folders or the current directory.
Removing a project only changes the list. Use ./ before a folder whose name
matches a command. Press w for a worktree, ? for keys and F6 for workbench focus.

context prints the current checkout, related worktrees and available actions.
usage claude reads status line JSON on stdin and saves usage percentages and reset times.
worktree add starts at HEAD by default. Relative paths resolve inside the
source checkout. With no --path the target is a sibling of the main checkout
named PROJECT-BRANCH with slashes replaced by hyphens. Success prints its path.";

pub struct Startup {
    pub paths: Vec<PathBuf>,
    pub preferred: Option<PathBuf>,
    pub shared: bool,
}

pub fn run(args: Vec<OsString>) -> io::Result<Option<Startup>> {
    if crate::tasks::handles(&args) {
        crate::tasks::run(args).map_err(|e| io::Error::other(format!("{e:#}")))?;
        return Ok(None);
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(None);
    }
    match args.first().and_then(|s| s.to_str()) {
        Some("usage") if args.len() == 2 && args[1] == "claude" => {
            crate::usage::status_line()?;
            return Ok(None);
        }
        Some("project") => match &args[1..] {
            [cmd] if cmd == "list" => {
                for path in registry::read()? {
                    println!("{}", clean(&path.to_string_lossy()));
                }
            }
            [cmd, dir] if cmd == "add" => {
                registry::add(Path::new(dir))?;
            }
            [cmd, dir] if cmd == "scan" => {
                for path in crate::discovery::scan(Path::new(dir), &Default::default())? {
                    println!("{}", clean(&path.to_string_lossy()));
                }
            }
            [cmd, flag, dir] if cmd == "add" && flag == "--recursive" => {
                let paths = crate::discovery::scan(Path::new(dir), &Default::default())?;
                if paths.is_empty() {
                    return Err(io::Error::other("No Git repositories found"));
                }
                registry::import(&paths)?;
            }
            [cmd, dir] if cmd == "remove" => {
                registry::remove(Path::new(dir))?;
            }
            _ => return Err(io::Error::other(USAGE)),
        },
        Some("context") => {
            if args.len() > 2 {
                return Err(io::Error::other(USAGE));
            }
            let path = args.get(1).map_or(Path::new("."), Path::new);
            let (active, trees) = discover(path)?;
            let tree = &trees[active];
            println!(
                "Project  {}\nCurrent  {}\nWorktrees",
                clean(&tree.project.to_string_lossy()),
                clean(&tree.root.to_string_lossy())
            );
            for (i, t) in trees.iter().enumerate() {
                println!(
                    "{} {}  {}",
                    if i == active { "*" } else { " " },
                    clean(&t.branch),
                    clean(&t.root.to_string_lossy())
                )
            }
            if tree.git {
                println!(
                    "Create with slc worktree add BRANCH --repo FOLDER [--base REF | --existing] [--path PATH]."
                );
            }
            println!("Use slc task --help for assignments and subline-terminal for sessions.");
        }
        Some("worktree") => {
            let request = parse(&args[1..])?;
            let path = request
                .run()
                .map_err(|e| io::Error::other(clean(&e.replace('\n', " "))))?;
            println!("{}", path.display());
        }
        _ => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                return Err(io::Error::other("Run in an interactive terminal"));
            }
            return startup(&args).map(Some);
        }
    }
    Ok(None)
}

fn startup(args: &[OsString]) -> io::Result<Startup> {
    let (shared, window, folders) = match args {
        [flag, rest @ ..] if flag == "--isolated" => (false, false, rest),
        [flag, rest @ ..] if flag == "--window" => (true, true, rest),
        _ => (true, false, args),
    };
    let mut paths = Vec::new();
    for folder in folders {
        let path = Path::new(folder);
        if !path.is_dir() {
            return Err(io::Error::other(format!(
                "Expected a directory: {}",
                clean(&path.to_string_lossy())
            )));
        }
        let path = path.canonicalize()?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    // The first argument may be a linked checkout or one of its subdirectories.
    // Keep that preference local even though the registry stores the main root.
    let mut preferred = paths.first().cloned();
    if !shared {
        if paths.is_empty() {
            paths.push(env::current_dir()?);
        }
    } else if !paths.is_empty() {
        paths = registry::extend(&paths, false)?;
    } else {
        paths = registry::read()?;
        if paths.is_empty() && !window {
            let cwd = env::current_dir()?;
            let home = env::var_os("HOME").and_then(|p| PathBuf::from(p).canonicalize().ok());
            if home.as_ref() != Some(&cwd) {
                paths = registry::extend(std::slice::from_ref(&cwd), true)?;
                preferred = Some(cwd);
            }
        }
    }
    Ok(Startup {
        paths,
        preferred,
        shared,
    })
}

pub(crate) fn discover(path: &Path) -> io::Result<(usize, Vec<Tree>)> {
    let path = path.canonicalize()?;
    let trees = projects::direct(std::slice::from_ref(&path));
    let active = trees
        .iter()
        .enumerate()
        .filter(|(_, t)| path.starts_with(&t.root))
        .max_by_key(|(_, t)| t.root.components().count())
        .map(|(i, _)| i)
        .ok_or_else(|| io::Error::other("No checkout found"))?;
    Ok((active, trees))
}

fn parse(args: &[OsString]) -> io::Result<add::Request> {
    let fail = || io::Error::other(USAGE);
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
    let (i, trees) = discover(repo)?;
    if !trees[i].git {
        return Err(io::Error::other("A Git checkout is required"));
    }
    Ok(add::Request {
        source: trees[i].clone(),
        branch: name.to_str().ok_or_else(fail)?.into(),
        base: base.unwrap_or_default().into(),
        existing,
        path: target.unwrap_or_default().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_uses_only_explicit_folders_in_input_order() {
        let tmp = tempfile::tempdir().unwrap();
        let one = tmp.path().canonicalize().unwrap();
        let two = one.join("nested");
        std::fs::create_dir(&two).unwrap();
        let launch = startup(&[
            "--isolated".into(),
            two.clone().into_os_string(),
            one.clone().into_os_string(),
            two.clone().into_os_string(),
        ])
        .unwrap();
        assert!(!launch.shared);
        assert_eq!(launch.preferred.as_ref(), Some(&two));
        assert_eq!(launch.paths, [two, one]);
        assert_eq!(
            startup(&["--isolated".into()]).unwrap().paths,
            [env::current_dir().unwrap()]
        );
    }
}
