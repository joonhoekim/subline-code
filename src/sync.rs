//! Refresh only the visible resources. The workers send contents back, never
//! selection, scroll offsets or focus. Slow Git operations cannot stall file reads.
use crate::{
    App, Page, Panel, changes,
    files::{FileStamp, Listing, Preview, TreeWatch},
    panes::Passive,
    sessions::clean,
};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

pub struct Updates {
    files: Worker<FileJob, FileUpdate>,
    git: Worker<GitJob, GitUpdate>,
}

impl Updates {
    pub fn start() -> Self {
        Self {
            files: Worker::start(Duration::from_millis(700), FileJob::read),
            git: Worker::start(Duration::from_secs(3), GitJob::read),
        }
    }

    pub fn tick(&mut self, app: &mut App) -> bool {
        if app.trees.get(app.selected).is_none() {
            return false;
        }
        let files = self.files.tick(app, FileJob::visible, FileUpdate::apply);
        if app.current().changes_requested && self.git.next.is_some() {
            self.git.next = Some(Instant::now());
        }
        let git = self.git.tick(app, GitJob::visible, GitUpdate::apply);
        files || git
    }
}

// Keep at most one request in flight. A long scan gets the same idle interval
// as a short one, instead of immediately starting another scan.
struct Worker<J, R> {
    send: mpsc::Sender<J>,
    replies: mpsc::Receiver<R>,
    next: Option<Instant>,
    interval: Duration,
}

impl<J: Send + 'static, R: Send + 'static> Worker<J, R> {
    fn start(interval: Duration, read: fn(J) -> R) -> Self {
        let (send, requests) = mpsc::channel();
        let (publish, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for job in requests {
                if publish.send(read(job)).is_err() {
                    break;
                }
            }
        });
        Self {
            send,
            replies,
            interval,
            next: Some(Instant::now()),
        }
    }

    fn tick(
        &mut self,
        app: &mut App,
        visible: fn(&App) -> Option<J>,
        apply: fn(R, &mut App) -> bool,
    ) -> bool {
        let now = Instant::now();
        if let Ok(result) = self.replies.try_recv() {
            self.next = Some(now + self.interval);
            return apply(result, app);
        }
        if self.next.is_some_and(|t| now >= t)
            && let Some(job) = visible(app)
        {
            let _ = self.send.send(job);
            self.next = None;
        }
        false
    }
}

fn visible(app: &App, panel: Panel) -> bool {
    !app.layout.right.is_empty() && app.current().panel == panel
}

fn panes(app: &App) -> impl Iterator<Item = (usize, &Page)> {
    app.layout.geometry.panes.iter().filter_map(|pane| {
        let tab = app.current().tabs.get(pane.tab)?;
        Some((pane.tab, &tab.page))
    })
}

struct FileJob {
    generation: u64,
    tree: Option<TreeWatch>,
    files: Vec<(usize, PathBuf, Option<FileStamp>)>,
}

struct FileUpdate {
    generation: u64,
    tree: Option<Listing>,
    files: Vec<(usize, PathBuf, Preview)>,
}

impl FileJob {
    fn visible(app: &App) -> Option<Self> {
        let w = app.current();
        let tree = visible(app, Panel::Files).then(|| w.files.watch());
        let mut files = vec![];
        for (i, page) in panes(app) {
            if let Page::File(path) = page {
                let stamp = if w.active == Some(i) {
                    w.files.preview_stamp()
                } else if let Some(Passive::File(f)) = app.passive.get(&i) {
                    Some(f.stamp())
                } else {
                    None
                };
                files.push((i, path.clone(), stamp));
            }
        }
        (tree.is_some() || !files.is_empty()).then(|| Self {
            generation: w.files.generation(),
            tree,
            files,
        })
    }

    fn read(self) -> FileUpdate {
        let files = self
            .files
            .into_iter()
            .filter_map(|(i, path, stamp)| {
                let preview = Preview::changed(&path, stamp)?;
                Some((i, path, preview))
            })
            .collect();
        FileUpdate {
            generation: self.generation,
            tree: self.tree.and_then(TreeWatch::scan),
            files,
        }
    }
}

impl FileUpdate {
    fn apply(self, app: &mut App) -> bool {
        // The generation belongs to a specific Files instance and changes on
        // explicit loads, folder toggles and tab switches, including A -> B -> A.
        if app.current().files.generation() != self.generation {
            return false;
        }
        let mut changed = visible(app, Panel::Files)
            && self
                .tree
                .is_some_and(|tree| app.current_mut().files.install_tree(tree));
        for (index, path, preview) in self.files {
            if !panes(app)
                .any(|(i, page)| i == index && matches!(page, Page::File(p) if p == &path))
            {
                continue;
            }
            let w = app.current();
            let top = w.tabs[index].top;
            if w.active == Some(index) {
                preview.set_top(if w.files.path() == Some(path.as_path()) {
                    w.files.top()
                } else {
                    top
                });
                app.current_mut().files.install_preview(preview);
            } else {
                preview.set_top(match app.passive.get(&index) {
                    Some(Passive::File(old)) => old.top(),
                    _ => top,
                });
                app.passive.insert(index, Passive::File(preview));
            }
            changed = true;
        }
        changed
    }
}

struct GitJob {
    generation: u64,
    root: PathBuf,
    children: Option<Vec<PathBuf>>,
    diffs: Vec<(usize, changes::Key)>,
}

struct GitUpdate {
    generation: u64,
    children: Option<Vec<PathBuf>>,
    changes: changes::Report,
    diffs: Vec<(usize, changes::Key, Vec<String>)>,
}

impl GitJob {
    fn visible(app: &App) -> Option<Self> {
        let w = app.current();
        let diffs: Vec<_> = panes(app)
            .filter_map(|(i, page)| match page {
                Page::Diff(path) => Some((i, path.clone())),
                _ => None,
            })
            .collect();
        (visible(app, Panel::Changes) || !diffs.is_empty()).then(|| Self {
            generation: w.files.generation(),
            root: w.tree.root.clone(),
            children: (!w.tree.git).then(|| {
                // Only checkouts in this folder belong in the combined diff.
                // A project's linked worktrees can live elsewhere.
                app.trees
                    .iter()
                    .filter(|child| {
                        child.tree.git
                            && child.tree.folder.is_some()
                            && child.tree.root.parent() == Some(w.tree.root.as_path())
                    })
                    .filter_map(|child| child.tree.root.file_name().map(PathBuf::from))
                    .collect()
            }),
            diffs,
        })
    }

    fn read(self) -> GitUpdate {
        let changes = changes::scan(&self.root, self.children.as_deref());
        let diffs = self
            .diffs
            .into_iter()
            .map(|(i, path)| {
                let lines = changes
                    .diff(&self.root, &path)
                    .unwrap_or_else(|e| vec![clean(&e)]);
                (i, path, lines)
            })
            .collect();
        GitUpdate {
            generation: self.generation,
            children: self.children,
            changes,
            diffs,
        }
    }
}

impl GitUpdate {
    fn apply(self, app: &mut App) -> bool {
        if app.current().files.generation() != self.generation
            || !GitJob::visible(app).is_some_and(|job| job.children == self.children)
        {
            return false;
        }
        let mut changed = app.current_mut().set_changes(self.changes);
        for (index, path, lines) in self.diffs {
            if !panes(app)
                .any(|(i, page)| i == index && matches!(page, Page::Diff(p) if p == &path))
            {
                continue;
            }
            if app.current().active == Some(index) {
                if app.diff != lines {
                    app.diff = lines;
                    changed = true;
                }
            } else if !matches!(app.passive.get(&index), Some(Passive::Diff(d)) if d == &lines) {
                app.passive.insert(index, Passive::Diff(lines));
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::Pane;
    use ratatui::layout::Rect;
    use std::{fs, process::Command};

    fn pane(tab: usize) -> Pane {
        Pane {
            tab,
            area: Rect::new(0, 0, 40, 12),
            task_end: 0,
        }
    }

    #[test]
    fn visible_files_use_current_scroll_and_discard_late_replies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let a = root.join("a");
        let b = root.join("b");
        for path in [&a, &b] {
            fs::write(path, "old\n".repeat(25)).unwrap();
        }
        let mut app = App::new(vec![root]).unwrap();
        app.current_mut().open(Page::File(a.clone()));
        app.current_mut().open(Page::File(b.clone()));
        app.load().unwrap();
        app.passive
            .insert(0, Passive::File(Preview::load(&a, 3).unwrap()));
        app.layout.geometry.panes = vec![pane(0), pane(1)];
        assert!(!FileJob::visible(&app).unwrap().read().apply(&mut app));

        for path in [&a, &b] {
            fs::write(path, "changed\n".repeat(25)).unwrap();
        }
        let update = FileJob::visible(&app).unwrap().read();
        app.current_mut().files.scroll(7);
        assert!(update.apply(&mut app));
        assert_eq!(app.current().files.top(), 7);
        assert!(matches!(app.passive.get(&0), Some(Passive::File(p)) if p.top() == 3));
        assert_eq!(app.current().active, Some(1));
        assert!(!FileJob::visible(&app).unwrap().read().apply(&mut app));

        fs::remove_file(&b).unwrap();
        let late = FileJob::visible(&app).unwrap().read();
        app.current_mut().select(0);
        app.load().unwrap();
        fs::write(&b, "newest").unwrap();
        app.current_mut().select(1);
        app.load().unwrap();
        assert!(!late.apply(&mut app));
        assert!(Preview::changed(&b, app.current().files.preview_stamp()).is_none());
    }

    #[test]
    fn folder_refresh_keeps_repository_identity_in_selection_and_split_diffs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let init = |name| {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args(["init", "-q", name])
                    .status()
                    .unwrap()
                    .success()
            );
        };
        init("alpha");
        init("beta");
        fs::write(root.join("alpha/file"), "first").unwrap();
        fs::write(root.join("beta/file"), "second").unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        app.current_mut().panel = Panel::Changes;
        app.layout.right = Rect::new(0, 0, 24, 15);
        let read = |app: &App| GitJob::visible(app).unwrap().read();
        assert!(read(&app).apply(&mut app));
        app.current_mut().change = 1;
        app.current_mut().open(Page::Diff("alpha/file".into()));
        app.current_mut().open(Page::Diff("beta/file".into()));
        app.layout.geometry.panes.extend([pane(0), pane(1)]);
        fs::write(root.join("alpha/another"), "new").unwrap();
        fs::write(root.join("beta/file"), "updated").unwrap();
        assert!(read(&app).apply(&mut app));
        assert_eq!(app.current().change, 2);
        assert!(
            matches!(app.passive.get(&0),Some(Passive::Diff(d)) if d.iter().any(|s| s == "+first"))
        );
        assert!(app.diff.iter().any(|s| s == "+updated"));
        let stale = read(&app);
        init("gamma");
        app.rediscover().unwrap();
        assert!(!stale.apply(&mut app));
        fs::remove_file(root.join("beta/file")).unwrap();
        assert!(read(&app).apply(&mut app));
        assert_eq!(app.current().changes.groups.len(), 3);
        assert_eq!(app.diff, ["No remaining changes"]);
    }

    #[test]
    fn git_updates_follow_paths_and_stop_when_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let status = Command::new("git")
            .current_dir(&root)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(status.success());
        fs::write(root.join("z"), "first").unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        assert!(GitJob::visible(&app).is_none());
        app.current_mut().panel = Panel::Changes;
        assert!(GitJob::visible(&app).is_none());
        app.layout.right = Rect::new(0, 0, 23, 20);
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        app.current_mut().open(Page::Diff("z".into()));
        app.layout.geometry.panes.push(pane(0));
        app.layout.right = Rect::default();
        fs::write(root.join("a"), "other").unwrap();
        fs::write(root.join("z"), "next").unwrap();
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert_eq!(app.current().change, 1);
        assert!(app.diff.iter().any(|line| line == "+next"));
        fs::remove_file(root.join("z")).unwrap();
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert_eq!(app.diff, ["No remaining changes"]);
        let stale = GitJob::visible(&app).unwrap().read();
        app.layout.geometry.panes.clear();
        assert!(!stale.apply(&mut app));
        assert!(GitJob::visible(&app).is_none());
    }
}
