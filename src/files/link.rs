//! Where a link of a document leads.
use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Destination {
    Web(String),
    /// A file of the worktree, and the part after `#`.
    File(PathBuf, Option<String>),
    /// A place in the document itself.
    Here(String),
}

/// Follow a link in `document`. Files outside `root` stay closed.
pub fn resolve(root: &Path, document: &Path, target: &str) -> Result<Destination, String> {
    let target = target.trim();
    if let Some((scheme, rest)) = target.split_once(':')
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        let web = ["http", "https"]
            .iter()
            .any(|s| scheme.eq_ignore_ascii_case(s));
        if web && rest.starts_with("//") && !target.contains(char::is_whitespace) {
            return Ok(Destination::Web(target.into()));
        }
        // `notes:2.md` is a name, and so is a drive letter nobody has here.
        let file = document.parent().and_then(|dir| join(dir, target));
        if !file.is_some_and(|file| file.is_file()) {
            return Err(format!("Links with {scheme}: are not opened"));
        }
    }
    let (path, part) = match target.split_once('#') {
        Some((path, part)) => (path, Some(decode(part)).filter(|p| !p.is_empty())),
        None => (target, None),
    };
    if path.is_empty() {
        return Ok(Destination::Here(part.unwrap_or_default()));
    }
    // A leading slash means the top of the worktree, as on a code host.
    let base = if path.starts_with('/') {
        Some(root)
    } else {
        document.parent()
    };
    let joined = base.and_then(|base| join(base, path.trim_start_matches('/')));
    let file = joined
        .filter(|p| p.starts_with(root))
        .ok_or("This link leaves the worktree")?;
    let missing = |_| format!("Not found · {path}");
    let real = file.canonicalize().map_err(missing)?;
    if !real.starts_with(root) {
        return Err("This link leaves the worktree".into());
    }
    if !real.is_file() {
        return Err(format!("Not a file · {path}"));
    }
    Ok(Destination::File(real, part))
}

/// The line that `L12` or `L12-L20` names, counted from zero.
pub fn line(part: &str) -> Option<usize> {
    let digits = part.strip_prefix('L')?;
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<usize>().ok()?.checked_sub(1)
}

/// The path of a link, without looking at the disk.
pub(super) fn join(base: &Path, target: &str) -> Option<PathBuf> {
    let target = target.split(['?', '#']).next().unwrap_or_default();
    let mut path = base.to_owned();
    for part in Path::new(&decode(target)).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::ParentDir => {
                if !path.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(path)
}

/// The path of a `file:` address and the part after `#`.
pub fn file_url(url: &str) -> Option<(PathBuf, Option<String>)> {
    let rest = url.get(7..)?;
    let (path, part) = match rest.split_once('#') {
        Some((path, part)) => (path, Some(decode(part))),
        None => (rest, None),
    };
    Some((decode(&path[path.find('/')?..]).into(), part))
}

/// Undo percent encoding. Text that is not encoded properly stays as it is.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let digit = |i: usize| after.get(i).and_then(|&b| (b as char).to_digit(16));
        if b == b'%'
            && let (Some(high), Some(low)) = (digit(0), digit(1))
        {
            bytes.push((high * 16 + low) as u8);
            rest = &after[2..];
        } else {
            bytes.push(b);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_file_address_names_a_path_whatever_machine_it_carries() {
        let url = |text| file_url(text).unwrap();
        assert_eq!(url("file:///a%20b#L3"), ("/a b".into(), Some("L3".into())));
        assert_eq!(url("file://desk/tmp/x"), ("/tmp/x".into(), None));
        assert_eq!(file_url("file://desk"), None);
    }

    #[test]
    fn links_reach_files_of_the_worktree_and_the_web_only() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().canonicalize().unwrap();
        let root = outer.join("root");
        fs::create_dir_all(root.join("docs/more")).unwrap();
        for name in [
            "a b.md",
            "docs/notes:2.md",
            "docs/한글.md",
            "docs/index.md",
            "../secret",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        std::os::unix::fs::symlink(outer.join("secret"), root.join("way-out")).unwrap();
        let document = root.join("docs/index.md");
        let go = |target: &str| resolve(&root, &document, target);
        let file = |name: &str, part: Option<&str>| {
            Ok(Destination::File(root.join(name), part.map(str::to_owned)))
        };
        assert_eq!(go("../a%20b.md#L3"), file("a b.md", Some("L3")));
        assert_eq!(go("%ED%95%9C글.md"), file("docs/한글.md", None));
        assert_eq!(go("/a b.md?plain=1"), file("a b.md", None));
        assert_eq!(go("notes:2.md"), file("docs/notes:2.md", None));
        assert_eq!(go("#part-1"), Ok(Destination::Here("part-1".into())));
        let web = "https://example.org/a?b#c";
        assert_eq!(go(web), Ok(Destination::Web(web.into())));
        for bad in [
            "../../secret",
            "../way-out",
            "more",
            "missing.md",
            "javascript:alert(1)",
            "file:///etc/hostname",
            "mailto:a@example.org",
            "https:/one-slash",
            "%2e%2e/%2e%2e/secret",
        ] {
            assert!(go(bad).is_err(), "{bad}");
        }
        assert_eq!((line("L12"), line("L3-L9")), (Some(11), Some(2)));
        assert_eq!((line("L0"), line("Lines")), (None, None));
    }
}
