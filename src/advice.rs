//! What to do about a failure that the system or the database only names.
use std::path::Path;

/// A sentence to put behind `error`, where one helps.
pub fn on(error: &str) -> Option<&'static str> {
    let has = |parts: &[&str]| parts.iter().any(|part| error.contains(part));
    // SQLite reports a full disk as a failure of its shared memory, 4874, when
    // it opens a database.
    if has(&["os error 28)", "disk is full", "Error code 4874:"]) {
        Some("The disk is full. Free some space and try again")
    } else if has(&["os error 122)"]) {
        Some("Your quota on this disk is used up. Free some space and try again")
    } else if has(&[
        "os error 13)",
        "os error 30)",
        "unable to open database file",
        "attempt to write a readonly database",
    ]) {
        Some("slc may not write there. slc doctor shows its folders and their rights")
    } else {
        None
    }
}

/// `error` with its advice.
pub fn with(error: &str) -> String {
    match on(error) {
        Some(advice) => format!("{error}. {advice}"),
        None => error.to_owned(),
    }
}

pub fn has_git() -> bool {
    crate::config::on_path("git").is_some()
}

/// Why `folder` cannot be used as a checkout.
pub fn no_checkout(folder: &Path) -> String {
    match has_git() {
        false => "git is not installed or not on PATH".into(),
        true => format!("{} is not in a Git checkout", folder.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_and_missing_rights_come_with_what_to_do() {
        for (code, says) in [(28, "Free some space"), (13, "slc doctor")] {
            let error = std::io::Error::from_raw_os_error(code).to_string();
            let text = with(&error);
            assert!(text.starts_with(&error) && text.contains(says), "{text}");
        }
        let database = "disk I/O error: Error code 4874: disk I/O error";
        assert!(with(database).contains("disk is full"));
        assert_eq!(with("No such pull request"), "No such pull request");
    }
}
