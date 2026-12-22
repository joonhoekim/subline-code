//! Directory navigation and cancellable Git discovery for the shared project list.
use crate::{Action, discovery, sessions::clean};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Row(usize),
    Up,
    Home,
    Edit,
    NewFolder,
    Hidden,
    Scan,
    All,
    Back,
}

pub struct Choice {
    pub path: PathBuf,
    pub checked: bool,
    pub registered: bool,
}

pub struct Scan {
    cancel: Arc<AtomicBool>,
    results: mpsc::Receiver<io::Result<Vec<PathBuf>>>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub enum View {
    Folders,
    Edit(String),
    NewFolder(String),
    Searching(Scan),
    Review(Vec<Choice>),
}

pub struct Picker {
    pub folder: PathBuf,
    pub folders: Vec<PathBuf>,
    pub view: View,
    pub index: usize,
    viewport: crate::viewport::Viewport,
    pub hidden: bool,
}

pub enum Outcome {
    Cancel,
    Add(PathBuf),
    Import(Vec<PathBuf>),
    Stay,
}

fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Home unavailable"))
}

impl Picker {
    pub fn new(folder: &Path) -> io::Result<Self> {
        let mut picker = Self {
            folder: PathBuf::new(),
            folders: Vec::new(),
            index: 0,
            viewport: Default::default(),
            hidden: false,
            view: View::Folders,
        };
        picker.navigate(folder)?;
        Ok(picker)
    }

    fn navigate(&mut self, path: &Path) -> io::Result<()> {
        let path = path.canonicalize()?;
        let mut rows: Vec<_> = fs::read_dir(&path)?
            .flatten()
            .filter(|entry| self.hidden || !entry.file_name().as_encoded_bytes().starts_with(b"."))
            .filter(|entry| {
                entry
                    .file_type()
                    .is_ok_and(|t| t.is_dir() || t.is_symlink() && entry.path().is_dir())
            })
            .map(|entry| entry.path())
            .collect();
        rows.sort_by_cached_key(|p| p.file_name().unwrap().to_string_lossy().to_lowercase());
        self.index = rows.iter().position(|p| *p == self.folder).unwrap_or(0);
        self.viewport = Default::default();
        self.folder = path;
        self.folders = rows;
        self.view = View::Folders;
        Ok(())
    }

    fn scan(&mut self) {
        let folder = self.folder.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (send, results) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(discovery::scan(&folder, &flag));
        });
        self.view = View::Searching(Scan { cancel, results });
    }

    pub fn poll(&mut self, registered: &[PathBuf]) -> Result<bool, String> {
        let View::Searching(job) = &self.view else {
            return Ok(false);
        };
        let result = match job.results.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
            Err(_) => Err(io::Error::other("Search stopped unexpectedly")),
        };
        self.view = View::Folders;
        let paths = result.map_err(|e| clean(&e.to_string()))?;
        self.view = View::Review(
            paths
                .into_iter()
                .map(|path| {
                    let registered = registered.contains(&path);
                    Choice {
                        path,
                        registered,
                        checked: !registered,
                    }
                })
                .collect(),
        );
        self.index = 0;
        self.viewport = Default::default();
        Ok(true)
    }

    fn len(&self) -> usize {
        match &self.view {
            View::Folders => self.folders.len(),
            View::Review(rows) => rows.len(),
            _ => 0,
        }
    }

    pub fn first(&self, visible: usize) -> usize {
        self.viewport.layout(self.len(), visible, self.index)
    }

    fn move_by(&mut self, delta: isize) {
        self.viewport.follow();
        self.index = self
            .index
            .saturating_add_signed(delta)
            .min(self.len().saturating_sub(1));
    }

    fn edit(&mut self, input: &str) -> Result<(), String> {
        if !matches!(
            self.view,
            View::Edit(_) | View::NewFolder(_) | View::Folders
        ) {
            return Ok(());
        }
        if input.chars().any(char::is_control) || input.len() > 4096 {
            return Err("Enter one folder path".into());
        }
        if let View::Edit(text) | View::NewFolder(text) = &mut self.view {
            if text.len() + input.len() > 4096 {
                return Err("Input is too long".into());
            }
            text.push_str(input)
        } else {
            self.view = View::Edit(input.into());
        }
        Ok(())
    }

    pub fn event(
        &mut self,
        event: Event,
        hit: Option<Action>,
        visible: usize,
    ) -> Result<Outcome, String> {
        use Command::*;
        use Outcome::*;
        let visible = visible.max(1);
        let action = match event {
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => hit,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    let delta = if m.kind == MouseEventKind::ScrollUp {
                        -3
                    } else {
                        3
                    };
                    self.viewport.scroll(delta);
                    None
                }
                _ => None,
            },
            Event::Paste(text) => {
                self.edit(&text)?;
                None
            }
            Event::Key(k) => match k.code {
                Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return Ok(Cancel),
                Key::Esc => Some(Action::Picker(Back)),
                Key::Enter if matches!(self.view, View::Folders) => {
                    Some(Action::Picker(Row(self.index)))
                }
                Key::Enter => Some(Action::Submit),
                key if matches!(self.view, View::Edit(_) | View::NewFolder(_)) => {
                    let (View::Edit(text) | View::NewFolder(text)) = &mut self.view else {
                        unreachable!()
                    };
                    match key {
                        Key::Backspace => {
                            text.pop();
                        }
                        Key::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                            text.clear()
                        }
                        Key::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                            self.edit(&c.to_string())?
                        }
                        _ => (),
                    }
                    None
                }
                Key::Up => {
                    self.move_by(-1);
                    None
                }
                Key::Down => {
                    self.move_by(1);
                    None
                }
                Key::PageUp => {
                    self.move_by(-(visible as isize));
                    None
                }
                Key::PageDown => {
                    self.move_by(visible as isize);
                    None
                }
                Key::Home => {
                    self.move_by(isize::MIN);
                    None
                }
                Key::End => {
                    self.move_by(isize::MAX);
                    None
                }
                Key::Left | Key::Backspace => Some(Action::Picker(Up)),
                Key::Right | Key::Char(' ') => Some(Action::Picker(Row(self.index))),
                Key::Char('a') if matches!(self.view, View::Review(_)) => Some(Action::Picker(All)),
                Key::Char('a') => Some(Action::Submit),
                Key::Char('n') => Some(Action::Picker(NewFolder)),
                Key::Char('s') => Some(Action::Picker(Scan)),
                Key::Char('h') => Some(Action::Picker(Home)),
                Key::Char('.') => Some(Action::Picker(Hidden)),
                Key::F(2) => Some(Action::Picker(Edit)),
                Key::Char(c) => {
                    self.edit(&c.to_string())?;
                    None
                }
                _ => None,
            },
            _ => None,
        };
        let goto = match (action, &mut self.view) {
            (Some(Action::Cancel), _) => return Ok(Cancel),
            (Some(Action::Picker(Back)), View::Folders) => return Ok(Cancel),
            (Some(Action::Picker(Back | Up)), view) if !matches!(view, View::Folders) => {
                self.view = View::Folders;
                self.move_by(0);
                return Ok(Stay);
            }
            (Some(Action::Submit), View::Folders) => return Ok(Add(self.folder.clone())),
            (Some(Action::Submit), View::Review(rows)) => {
                let paths: Vec<_> = rows
                    .iter()
                    .filter(|row| row.checked)
                    .map(|row| row.path.clone())
                    .collect();
                if paths.is_empty() {
                    return Err("Select at least one new repository".into());
                }
                return Ok(Import(paths));
            }
            (Some(Action::Picker(NewFolder)), View::Folders) => {
                self.view = View::NewFolder(String::new());
                None
            }
            (Some(Action::Submit), View::NewFolder(name)) => {
                if name.trim().is_empty()
                    || matches!(name.as_str(), "." | "..")
                    || name.contains('/')
                {
                    return Err("Enter a single folder name".into());
                }
                let path = self.folder.join(name);
                fs::create_dir(&path).map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => "That name is already in use".into(),
                    _ => format!("Cannot create folder · {e}"),
                })?;
                // A failed registration can now be retried with Add folder.
                self.navigate(&path)
                    .map_err(|e| format!("Folder created but cannot open · {e}"))?;
                return Ok(Add(path));
            }
            (Some(Action::Submit), View::Edit(text)) => {
                let path = match text.as_str() {
                    "" => return Err("Enter a folder path".into()),
                    "~" => home().map_err(|e| e.to_string())?,
                    _ if text.starts_with("~/") => {
                        home().map_err(|e| e.to_string())?.join(&text[2..])
                    }
                    _ => self.folder.join(text),
                };
                Some(path)
            }
            (Some(Action::Picker(Row(i))), View::Folders) => self.folders.get(i).cloned(),
            (Some(Action::Picker(Up)), View::Folders) => self.folder.parent().map(Path::to_owned),
            (Some(Action::Picker(Home)), View::Folders) => Some(home().map_err(|e| e.to_string())?),
            (Some(Action::Picker(Edit)), View::Folders) => {
                self.edit("")?;
                None
            }
            (Some(Action::Picker(Hidden)), View::Folders) => {
                self.hidden = !self.hidden;
                Some(self.folder.clone())
            }
            (Some(Action::Picker(Scan)), View::Folders) => {
                self.scan();
                None
            }
            (Some(Action::Picker(Row(i))), View::Review(rows)) => {
                if let Some(row) = rows.get_mut(i) {
                    self.index = i;
                    if !row.registered {
                        row.checked = !row.checked;
                    }
                }
                None
            }
            (Some(Action::Picker(All)), View::Review(rows)) => {
                let check = rows.iter().any(|row| !row.registered && !row.checked);
                for row in rows.iter_mut() {
                    row.checked = check && !row.registered
                }
                None
            }
            _ => None,
        };
        if let Some(path) = goto {
            self.navigate(&path)
                .map_err(|e| format!("Cannot open folder · {e}"))?;
        }
        Ok(Stay)
    }
}
