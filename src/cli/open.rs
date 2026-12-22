//! Open a window. Every argument list that names no command lands here.
use crate::{registry, sessions::clean};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
};

pub(super) const USAGE: &str = "slc [--window] [--layout NAME] [FOLDER ...]
slc --isolated [--layout NAME] [FOLDER ...]";

pub(super) const NOTES: &str =
    "Open the workbench. Folders join the shared project list. Without one it opens
that list, or adds the current folder when the list is empty.
--isolated leaves the list alone and shows only the folders given.
--layout NAME keeps this window's view under a name and brings it back.
Write ./ before a folder that is named like a command.
In the window, ? lists the keys and F12 jumps to anything by name.
";

pub struct Startup {
    pub paths: Vec<PathBuf>,
    pub preferred: Option<PathBuf>,
    pub shared: bool,
    pub layout: Option<crate::layout_store::Key>,
}

/// What is meant by a first word that is neither a command nor a folder.
fn unknown(args: &[OsString]) -> Option<String> {
    let word = args.first()?;
    let known = ["--layout", "--isolated", "--window"];
    if known.iter().any(|k| word == k) || Path::new(word).is_dir() {
        return None;
    }
    let word = clean(&word.to_string_lossy());
    Some(format!(
        "{word} is neither a command nor a folder. See slc --help"
    ))
}

pub(super) fn run(args: &[OsString]) -> io::Result<Startup> {
    if let Some(problem) = unknown(args) {
        return Err(io::Error::other(problem));
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Run in an interactive terminal"));
    }
    startup(args)
}

fn startup(mut args: &[OsString]) -> io::Result<Startup> {
    let mut shared = true;
    let mut window = false;
    let mut name = None;
    while let [flag, rest @ ..] = args {
        if flag == "--layout" {
            let Some((value, tail)) = rest.split_first() else {
                return Err(io::Error::other("Expected --layout NAME"));
            };
            if name.replace(value.as_os_str()).is_some() {
                return Err(io::Error::other("Specify only one layout"));
            }
            args = tail;
        } else if flag == "--isolated" || flag == "--window" {
            if !shared || window {
                return Err(io::Error::other("Choose either --isolated or --window"));
            }
            window = flag == "--window";
            shared = window;
            args = rest;
        } else {
            break;
        }
    }
    let layout =
        crate::layout_store::Key::resolve(name, env::var_os("SUBLINE_CODE_LAYOUT").as_deref())?;
    let mut paths = Vec::new();
    for folder in args {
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
        layout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_flags_accept_either_order_and_reject_missing_or_unsafe_names() {
        for args in [
            ["--layout", "desk", "--isolated"],
            ["--isolated", "--layout", "desk"],
        ] {
            let launch = startup(&args.map(OsString::from)).unwrap();
            assert!(!launch.shared);
            assert_eq!(
                launch.layout,
                crate::layout_store::Key::resolve(Some("desk".as_ref()), None).unwrap()
            );
        }
        for args in [
            &["--layout"][..],
            &["--layout", "../other"],
            &["--layout", "a", "--layout", "b"],
        ] {
            assert!(startup(&args.iter().map(OsString::from).collect::<Vec<_>>()).is_err());
        }
    }

    #[test]
    fn a_word_that_is_neither_a_command_nor_a_folder_is_named() {
        let said = unknown(&["worktrees".into()]).unwrap();
        assert!(said.contains("worktrees is neither") && said.contains("--help"));
        assert!(unknown(&["--colour".into()]).is_some());
        for fine in [&["."][..], &["--window"], &["--layout", "x"], &[]] {
            assert_eq!(
                unknown(&fine.iter().map(OsString::from).collect::<Vec<_>>()),
                None
            );
        }
    }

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
