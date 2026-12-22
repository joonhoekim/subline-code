//! File systems mounted inside a folder. Git and a recursive delete go through
//! a mount point and would empty a folder that lives somewhere else.
use std::path::{Path, PathBuf};

/// Refuse a folder that is a mount point or has one inside.
pub fn refuse(root: &Path) -> Result<(), String> {
    match inside(root)? {
        None => Ok(()),
        Some(at) => Err(format!(
            "Another folder or disk is mounted at {}. Unmount it first",
            at.display()
        )),
    }
}

#[cfg(target_os = "linux")]
fn inside(root: &Path) -> Result<Option<PathBuf>, String> {
    let list = std::fs::read("/proc/self/mountinfo")
        .map_err(|e| format!("Cannot check for mounted folders · {e}"))?;
    Ok(find(&list, root))
}

/// Only Linux can mount one folder inside another, and only its list is read.
#[cfg(not(target_os = "linux"))]
fn inside(_: &Path) -> Result<Option<PathBuf>, String> {
    Ok(None)
}

#[cfg(any(target_os = "linux", test))]
fn find(list: &[u8], root: &Path) -> Option<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    list.split(|&b| b == b'\n')
        .filter_map(|line| line.split(|&b| b == b' ').nth(4))
        .map(|field| PathBuf::from(OsStr::from_bytes(&unescape(field))))
        .find(|at| at.starts_with(root))
}

/// The kernel writes a space, tab, newline and backslash as `\040` and so on.
#[cfg(any(target_os = "linux", test))]
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut bytes = vec![];
    let mut rest = field;
    while let Some((&first, tail)) = rest.split_first() {
        let code = tail.get(..3).filter(|_| first == b'\\').and_then(|code| {
            let code = std::str::from_utf8(code).ok()?;
            u8::from_str_radix(code, 8).ok()
        });
        bytes.push(code.unwrap_or(first));
        rest = if code.is_some() { &tail[3..] } else { tail };
    }
    bytes
}

#[cfg(test)]
#[test]
fn a_mount_inside_is_found_by_its_real_name() {
    let list = b"21 1 8:1 / / rw - ext4 /dev/a rw\n\
        90 21 8:1 /home/gold /w/tree/data/a\\040b\\134 rw shared:1 - ext4 /dev/a rw\n";
    let find = |root: &str| find(list, Path::new(root));
    assert_eq!(find("/w/tree"), Some("/w/tree/data/a b\\".into()));
    assert_eq!(
        find("/w/tree/data/a b\\"),
        Some("/w/tree/data/a b\\".into())
    );
    assert_eq!(find("/w/tre"), None);
    assert_eq!(find("/w/tree/other"), None);
}
