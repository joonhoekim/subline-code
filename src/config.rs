//! The user's configuration folder.
use std::{env, io, path::PathBuf};

pub fn config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".config")))
        .filter(|dir| dir.is_absolute())
        .map(|d| d.join("slc"))
}

pub fn setting(name: &str) -> Result<Option<String>, String> {
    let Some(dir) = config_dir() else {
        return Ok(None);
    };
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read slc/{name} · {e}")),
    }
}

/// The program `name` on PATH. What a relative entry names changes with the
/// folder, so those do not count.
pub fn on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let mut files = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name));
    files.find(|file| file.is_file())
}
