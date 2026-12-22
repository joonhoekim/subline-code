use crate::sessions;
use std::{
    env, io,
    path::{self, Path, PathBuf},
};
use subline_terminal_proto::{self as wire, Notice, Request, Size};

const LOCAL_ONLY: &str = "SUBLINE_CODE_BROWSER_LOCAL_ONLY";

pub fn local_only() -> bool {
    env::var_os(LOCAL_ONLY).is_some_and(|value| value == "1")
}

pub struct Parent<'a> {
    pub daemon: &'a Path,
    pub session: wire::SessionId,
    pub local_only: bool,
}

pub enum LaunchError {
    Rejected(String),
    Unconfirmed(String),
}

impl From<String> for LaunchError {
    fn from(error: String) -> Self {
        Self::Rejected(error)
    }
}

/// The project whose settings count for a checkout or another folder.
pub fn project(root: &Path) -> PathBuf {
    crate::projects::direct(&[root.to_owned()])
        .into_iter()
        .find(|tree| root.starts_with(&tree.root))
        .map_or_else(|| root.to_owned(), |tree| tree.project)
}

pub fn launch(
    root: &Path,
    state_dir: &Path,
    run: i64,
    ticket: &str,
    command: &[String],
    parent: Option<Parent<'_>>,
) -> Result<(), LaunchError> {
    let error = |e: io::Error| e.to_string();
    let root = path::absolute(root).map_err(error)?;
    // The daemon falls back to home for a missing working directory.
    if !root.is_dir() {
        return Err(LaunchError::Rejected(format!(
            "Worktree unavailable: {}",
            root.display()
        )));
    }
    let exe = env::current_exe()
        .map_err(error)?
        .into_os_string()
        .into_string()
        .map_err(|_| "Executable path is not UTF-8".to_string())?;
    let mut argv = vec![exe, "__worker".into()];
    argv.extend_from_slice(command);

    let mut vars = wire::env::SessionEnv::default().vars();
    vars.retain(|v| {
        !v.starts_with(b"SUBLINE_CODE_")
            && !v.starts_with(b"SUBLINE_TERMINAL_ID=")
            && !v.starts_with(b"SUBLINE_TERMINAL_SESSION=")
            && !v.starts_with(b"SUBLINE_TERMINAL_REMOTE=")
    });
    let project = crate::projects::direct(std::slice::from_ref(&root))
        .into_iter()
        .find(|tree| root.starts_with(&tree.root))
        .map_or_else(|| root.clone(), |tree| tree.project);
    let settings = crate::project_settings::Stores::user().load(&project);
    sessions::replace_vars(&mut vars, &settings.environment());
    for name in ["SUBLINE_CODE_BROWSER", "SUBLINE_CODE_BROWSER_HEADLESS"] {
        if let Some(value) = env::var_os(name) {
            let mut setting = format!("{name}=").into_bytes();
            setting.extend(wire::env::os_bytes(&value));
            vars.push(setting);
        }
    }
    if local_only() || parent.as_ref().is_some_and(|p| p.local_only) {
        vars.push(format!("{LOCAL_ONLY}=1").into_bytes());
    }
    let state_dir = path::absolute(state_dir).map_err(error)?;
    let mut state = b"SUBLINE_CODE_STATE_DIR=".to_vec();
    state.extend(wire::env::os_bytes(state_dir.as_os_str()));
    vars.push(state);
    vars.push(format!("SUBLINE_CODE_RUN={run}").into_bytes());
    vars.push(format!("SUBLINE_CODE_TICKET={ticket}").into_bytes());
    // The worker bridge supplies the original daemon and session even when
    // the agent drops terminal environment variables in its command shell.
    let mut socket = if let Some(Parent {
        daemon,
        session: id,
        ..
    }) = parent
    {
        vars.retain(|v| !v.starts_with(b"SUBLINE_TERMINAL_SOCKET="));
        let mut target = b"SUBLINE_TERMINAL_SOCKET=".to_vec();
        target.extend(wire::env::os_bytes(daemon.as_os_str()));
        vars.push(target);
        vars.push(format!("SUBLINE_CODE_PARENT={id}").into_bytes());
        sessions::hello(wire::Stream::connect(daemon).map_err(error)?).map_err(error)?
    } else {
        if wire::remote::host().is_none()
            && let Some(id) = wire::env::own_session()
        {
            vars.push(format!("SUBLINE_CODE_PARENT={id}").into_bytes());
        }
        sessions::connect_for_creation().map_err(error)?
    };
    wire::write(&mut socket, &Request::Environment(vars)).map_err(error)?;
    let request = Request::New {
        name: Some(format!("{}{run}", sessions::WORKER_PREFIX)),
        size: Size {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
        cwd: Some(root),
        command: argv,
    };
    let uncertain = |e: io::Error| LaunchError::Unconfirmed(e.to_string());
    wire::write(&mut socket, &request).map_err(uncertain)?;
    match wire::read(&mut socket).map_err(uncertain)? {
        Some(Notice::Attached { .. }) => {
            // The session already exists. Closing the connection also detaches it.
            let _ = wire::write(&mut socket, &Request::Detach);
            Ok(())
        }
        Some(Notice::Error(reason)) => Err(LaunchError::Rejected(reason)),
        _ => Err(LaunchError::Unconfirmed(
            "No launch confirmation from subline-terminal".into(),
        )),
    }
}
