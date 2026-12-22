//! Files on the command line: texts to read, and what a worker names in its report.
use anyhow::{Context, Result, ensure};
use std::path::{Component, Path, PathBuf};
use subline_core::TEXT_LIMIT;

/// A goal, an answer or a report from a file, or from `-` for standard input.
pub(crate) fn text(path: &str) -> Result<String> {
    let mut text = crate::cli::read_text(path)?;
    ensure!(
        text.len() <= TEXT_LIMIT,
        "{path} has more than {TEXT_LIMIT} bytes. Name a longer file in the text instead"
    );
    // The end of the file, and not of the text.
    text.truncate(text.trim_end_matches(['\n', '\r']).len());
    Ok(text)
}

/// A changed file, relative to the worktree. It may be deleted by now.
fn changed(root: &Path, here: &Path, name: &str) -> Result<String> {
    let path = here.join(name);
    // The folder may be reached through a link.
    let real = match (path.parent().map(Path::canonicalize), path.file_name()) {
        (Some(Ok(folder)), Some(file)) => folder.join(file),
        _ => path,
    };
    let within = real.strip_prefix(root).ok();
    let normal = |p: &&Path| p.components().all(|c| matches!(c, Component::Normal(_)));
    let within = within.filter(|p| !p.as_os_str().is_empty()).filter(normal);
    let within = within
        .with_context(|| format!("{name} is no file inside the worktree {}", root.display()))?;
    Ok(within.to_str().context("expected a UTF-8 path")?.into())
}

pub(crate) fn all_changed(root: &Path, names: &[String]) -> Result<Vec<String>> {
    let here = std::env::current_dir()?;
    names.iter().map(|n| changed(root, &here, n)).collect()
}

/// The absolute path of the report file, which has to be there for the lead.
pub(crate) fn report(name: &str) -> Result<String> {
    let path: PathBuf = Path::new(name)
        .canonicalize()
        .with_context(|| format!("no report file {name}"))?;
    ensure!(path.is_file(), "{name} is not a file");
    path.into_os_string()
        .into_string()
        .ok()
        .context("expected a UTF-8 path")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_file_is_named_from_the_worktree_and_lies_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("tree/src")).unwrap();
        let tree = root.join("tree");
        std::os::unix::fs::symlink(&tree, root.join("link")).unwrap();
        let of = |here: &str, name: &str| changed(&tree, &root.join(here), name).ok();
        assert_eq!(of("tree/src", "gone.rs").as_deref(), Some("src/gone.rs"));
        assert_eq!(of("tree/src", "../a b.rs").as_deref(), Some("a b.rs"));
        assert_eq!(
            of("link", "gone/x.rs").as_deref(),
            None,
            "its folder is unknown"
        );
        assert_eq!(of("tree", "gone/x.rs").as_deref(), Some("gone/x.rs"));
        assert_eq!(of("link", "src/x.rs").as_deref(), Some("src/x.rs"));
        for outside in ["../x", "/etc/passwd", "gone/../../x", "..", ".", ""] {
            assert_eq!(of("tree", outside), None, "{outside}");
        }
    }
}
