//! Only executables in the user's configuration directory can become tools.
//! A checkout can supply the working directory but never the command.
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

/// What shows a web page in the default browser.
pub const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// Start the browser. The caller has checked that the address is one of the web.
pub fn browse(opener: &Path, url: &str) -> io::Result<Child> {
    Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

pub struct Tool {
    pub name: String,
    path: PathBuf,
}

pub fn discover(dir: &Path) -> Vec<Tool> {
    let mut tools: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().into_string().ok()?;
            let meta = path.metadata().ok()?;
            (path.is_absolute()
                && !name.starts_with('.')
                && !name.chars().any(char::is_control)
                && meta.is_file()
                && meta.permissions().mode() & 0o111 != 0)
                .then_some(Tool { name, path })
        })
        .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools
}

#[derive(Default)]
pub struct Running(Vec<(String, Child)>);

impl Running {
    pub fn launch(&mut self, tool: &Tool, root: &Path) -> Result<(), String> {
        // Keep stdin open for tools that use EOF to stop with the workbench.
        let child = Command::new(&tool.path)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{} · {e}", tool.name))?;
        self.0.push((tool.name.clone(), child));
        Ok(())
    }

    pub fn browse(&mut self, opener: &Path, url: &str) -> Result<(), String> {
        let name = opener.to_string_lossy().into_owned();
        let child = browse(opener, url).map_err(|e| format!("Cannot start {name} · {e}"))?;
        self.0.push((name, child));
        Ok(())
    }

    pub fn poll(&mut self) -> Option<String> {
        let mut error = None;
        self.0.retain_mut(|(name, child)| {
            match child.try_wait() {
                Ok(None) => return true,
                Ok(Some(status)) if !status.success() => error = Some(format!("{name} · {status}")),
                Err(e) => error = Some(format!("{name} · {e}")),
                _ => {}
            }
            false
        });
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_visible_executables_in_the_configuration_are_tools() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Z", "A tool", ".hidden", "notes"] {
            let p = dir.path().join(name);
            fs::write(&p, "").unwrap();
            if name != "notes" {
                fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        fs::create_dir(dir.path().join("folder")).unwrap();
        let names = discover(dir.path())
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["A tool", "Z"]);
    }
}
