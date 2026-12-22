//! Keep the files, folders and Git results on screen current.
use crate::{
    App, Page, Panel,
    app::{
        agents::ModeJob,
        branch::BranchJob,
        commit::{CommitJob, drafts::SaveJob},
        resources::SampleJob,
        room::RoomJob,
    },
    background::{Job, Pace, Reader, Source},
    blame::BlameJob,
    branch::fetch::FetchJob,
    changes::{self, load::Target, patch::shape::Shape},
    decisions::QuestionJob,
    diff::{Document, View, scope::Scopes},
    files::{Known, Listing, Preview, Ready, Table, TreeWatch, Unread, Wanted},
    find,
    forge::{
        issues::IssueJob,
        pulls::PullJob,
        requests::{self, RequestJob, SlowJob},
    },
    history::HistoryJob,
    labels::LabelsJob,
    notes::state::NotesJob,
    panes::Passive,
    resources::alert::{DiskJob, MemoryJob},
    sessions::clean,
};
use std::{path::PathBuf, time::Duration};

/// Every background reader of the window. Each has its own thread, so a slow
/// Git operation cannot stall file reads.
pub struct Updates(Vec<Box<dyn Source>>);

impl Updates {
    pub fn start() -> Self {
        Self(vec![
            Reader::<FileJob>::start(),
            Reader::<DocumentJob>::start(),
            Reader::<TableJob>::start(),
            Reader::<GitJob>::start(),
            Reader::<MarksJob>::start(),
            Reader::<CountJob>::start(),
            Reader::<NotesJob>::start(),
            Reader::<LabelsJob>::start(),
            Reader::<crate::facts::FactsJob>::start(),
            Reader::<HistoryJob>::start(),
            Reader::<BlameJob>::start(),
            Reader::<CommitJob>::start(),
            Reader::<SaveJob>::start(),
            Reader::<BranchJob>::start(),
            Reader::<FetchJob>::start(),
            Reader::<find::Request>::start(),
            Reader::<crate::transcript::job::RecordJob>::start(),
            Reader::<crate::past::state::UpdateJob>::start(),
            Reader::<crate::past::state::SearchJob>::start(),
            Reader::<crate::past::state::TokensJob>::start(),
            Reader::<crate::before::job::NoteJob>::start(),
            Reader::<PullJob>::start(),
            Reader::<IssueJob>::start(),
            Reader::<RequestJob>::start(),
            Reader::<SlowJob>::start(),
            Reader::<QuestionJob>::start(),
            Reader::<SampleJob>::start(),
            Reader::<MemoryJob>::start(),
            Reader::<DiskJob>::start(),
            Reader::<RoomJob>::start(),
            Reader::<ModeJob>::start(),
        ])
    }

    pub fn tick(&mut self, app: &mut App) -> bool {
        let mut changed = false;
        for source in &mut self.0 {
            changed |= source.tick(app);
        }
        changed
    }
}

fn visible(app: &App, panel: Panel) -> bool {
    !app.layout.right.is_empty() && app.current().panel == panel
}

pub fn panes(app: &App) -> impl Iterator<Item = (usize, &Page)> {
    app.layout.geometry.panes.iter().filter_map(|pane| {
        let tab = app.current().tabs.get(pane.tab)?;
        Some((pane.tab, &tab.page))
    })
}

fn waiting(app: &App, tab: usize) -> bool {
    app.file_preview(tab).is_some_and(Preview::waiting)
}

/// A part of a file or a document on screen is about to arrive.
pub fn reads(app: &App) -> bool {
    let reading = |i| {
        let file = app.file_preview(i);
        file.is_some_and(|f| f.unread().is_some() || f.table_wanted().is_some())
    };
    !app.trees.is_empty() && panes(app).any(|(i, _)| waiting(app, i) || reading(i))
}

impl App {
    /// Go to a heading that a link named before its document was read.
    fn settle_anchor(&mut self, index: usize) {
        if let Some(name) = self.file_preview(index).and_then(Preview::settle_anchor) {
            self.error = Some(clean(&format!("Not found · #{name}")));
        }
    }
}

/// Reads the rows on screen of files that are shown as a table.
struct TableJob(Vec<(usize, Wanted)>);

impl Job for TableJob {
    type Reply = Vec<(usize, Table)>;
    const PACE: Pace = Pace::fixed(Duration::ZERO);

    fn visible(app: &App) -> Option<Self> {
        app.trees.get(app.selected)?;
        let wanted = |(i, _)| Some((i, app.file_preview(i)?.table_wanted()?));
        let tables: Vec<_> = panes(app).filter_map(wanted).collect();
        (!tables.is_empty()).then_some(Self(tables))
    }

    fn read(self) -> Self::Reply {
        let tables = self.0.into_iter();
        tables.map(|(i, wanted)| (i, wanted.read())).collect()
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        let mut changed = false;
        for (index, table) in reply {
            let file = (index < app.trees.get(app.selected).map_or(0, |w| w.tabs.len()))
                .then(|| app.file_preview(index))
                .flatten();
            changed |= file.is_some_and(|file| file.install_table(table));
        }
        changed
    }
}

/// Turns the text of a long Markdown file into a document.
struct DocumentJob(Vec<(usize, Unread)>);

impl Job for DocumentJob {
    type Reply = Vec<(usize, Ready)>;
    const PACE: Pace = Pace::fixed(Duration::ZERO);

    fn visible(app: &App) -> Option<Self> {
        app.trees.get(app.selected)?;
        let unread = |(i, _)| Some((i, app.file_preview(i)?.unread()?));
        let documents: Vec<_> = panes(app).filter_map(unread).collect();
        (!documents.is_empty()).then_some(Self(documents))
    }

    fn read(self) -> Self::Reply {
        let documents = self.0.into_iter();
        documents.map(|(i, unread)| (i, unread.read())).collect()
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        let mut changed = false;
        for (index, ready) in reply {
            let Some(w) = app.trees.get_mut(app.selected) else {
                break;
            };
            let active = w.active == Some(index);
            let file = match app.passive.get_mut(&index) {
                _ if active => w.files.preview_mut(),
                Some(Passive::File(file)) => Some(&mut **file),
                _ => None,
            };
            if !file.is_some_and(|file| file.install_document(ready)) {
                continue;
            }
            app.settle_anchor(index);
            if active {
                app.restart_find();
            }
            changed = true;
        }
        changed
    }
}

struct FileJob {
    generation: u64,
    tree: Option<TreeWatch>,
    files: Vec<(usize, PathBuf, Option<Known>)>,
}

struct FileUpdate {
    generation: u64,
    tree: Option<Listing>,
    files: Vec<(usize, PathBuf, Preview)>,
}

impl Job for FileJob {
    type Reply = FileUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_millis(700));

    fn urgent(app: &App) -> bool {
        !app.trees.is_empty()
            && (panes(app).any(|(i, _)| waiting(app, i))
                || visible(app, Panel::Files) && app.current().files.unsettled())
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let tree = visible(app, Panel::Files).then(|| w.files.watch());
        let mut files = vec![];
        for (i, page) in panes(app) {
            if let Page::File(path) = page {
                let known = if w.active == Some(i) {
                    w.files.preview_known()
                } else if let Some(Passive::File(f)) = app.passive.get(&i) {
                    Some(f.known())
                } else {
                    None
                };
                files.push((i, path.clone(), known));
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
            .filter_map(|(i, path, known)| {
                let preview = Preview::changed(&path, known)?;
                Some((i, path, preview))
            })
            .collect();
        FileUpdate {
            generation: self.generation,
            tree: self.tree.and_then(TreeWatch::scan),
            files,
        }
    }

    fn apply(reply: FileUpdate, app: &mut App) -> bool {
        !app.trees.is_empty() && reply.apply(app)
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
            if let Some(old) = app.file_preview(index)
                && (w.active != Some(index) || w.files.path() == Some(path.as_path()))
            {
                preview.adopt(old);
            } else {
                preview.set_top(w.tabs[index].top);
                preview.set_view(w.tabs[index].text_view);
            }
            if w.active == Some(index) {
                app.current_mut().files.install_preview(preview);
            } else {
                app.passive.insert(index, Passive::File(Box::new(preview)));
            }
            app.settle_anchor(index);
            changed = true;
        }
        changed
    }
}

struct GitJob {
    generation: u64,
    root: PathBuf,
    children: Option<Vec<PathBuf>>,
    /// Each with how to show it and what it showed last.
    diffs: Vec<(Target, Shape, Option<u64>)>,
    asked: u64,
}

struct GitUpdate {
    generation: u64,
    root: PathBuf,
    children: Option<Vec<PathBuf>>,
    changes: changes::Report,
    diffs: Vec<(Target, Result<Option<Document>, String>)>,
    asked: u64,
}

/// The diffs on screen that can change or are not there yet.
fn diffs(app: &App) -> impl Iterator<Item = (Target, Shape, Option<u64>)> {
    let w = app.current();
    let root = &w.tree.root;
    panes(app).filter_map(move |(i, page)| {
        let target = page.target().filter(|t| !t.is_pull())?;
        let view = app.diffs.get(root, &target);
        let hide_space = w.tabs[i].text_view.hide_space;
        let shape = match view {
            Some(view) => view.shape(hide_space),
            None => Shape {
                hide_space,
                ..Default::default()
            },
        };
        let shown = view.filter(|v| v.document().is_some_and(|d| d.shape == shape));
        let old = shown.and_then(View::raw);
        (old.is_none() || !target.fixed()).then_some((target, shape, old))
    })
}

impl App {
    /// Whether something the user asked for is about to arrive.
    pub fn is_waiting(&self) -> bool {
        self.notes.saving()
            || !self.trees.is_empty() && requests::awaits_diff(self)
            || !self.trees.is_empty()
                && diffs(self).any(|(target, shape, _)| {
                    let root = &self.current().tree.root;
                    let view = self.diffs.get(root, &target);
                    view.is_none_or(|v| v.document().is_some_and(|d| d.shape != shape))
                })
    }
}

impl Job for GitJob {
    type Reply = GitUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_secs(3));

    fn urgent(app: &App) -> bool {
        let Some(w) = app.trees.get(app.selected) else {
            return false;
        };
        let new = |t: &Target| app.diffs.get(&w.tree.root, t).is_none();
        w.changes_requested
            || diffs(app).any(|(target, ..)| app.diffs.is_requested() || new(&target))
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let diffs: Vec<_> = diffs(app).collect();
        let choosing = app.overlay.is::<Scopes>();
        (visible(app, Panel::Changes) || choosing || !diffs.is_empty()).then(|| Self {
            generation: w.files.generation(),
            root: w.tree.root.clone(),
            children: w.git_children(&app.trees),
            diffs,
            asked: app.diffs.asked(),
        })
    }

    fn read(self) -> GitUpdate {
        let changes = changes::scan(&self.root, self.children.as_deref());
        let diffs = self
            .diffs
            .into_iter()
            .map(|(target, shape, old)| {
                let found = changes.load(&self.root, &target, &shape, old);
                (target, found.map(|new| new.map(Document::new)))
            })
            .collect();
        GitUpdate {
            generation: self.generation,
            root: self.root,
            children: self.children,
            changes,
            diffs,
            asked: self.asked,
        }
    }

    fn apply(reply: GitUpdate, app: &mut App) -> bool {
        !app.trees.is_empty() && reply.apply(app)
    }
}

impl GitUpdate {
    fn apply(self, app: &mut App) -> bool {
        if app.current().tree.root != self.root {
            return false;
        }
        app.diffs.answered(self.asked);
        let mut changed = false;
        // A diff has its own identity. A folder toggled meanwhile does not
        // make it wrong.
        for (target, found) in self.diffs {
            let mut tabs = app.current().tabs.iter();
            let tab = tabs.find(|t| t.page.target().as_ref() == Some(&target));
            let Some(top) = tab.map(|t| t.top) else {
                continue;
            };
            let book = app.book().clone();
            let new = app.diffs.install(&self.root, &target, found, top, &book);
            changed |= new && panes(app).any(|(_, page)| page.target().as_ref() == Some(&target));
        }
        if changed {
            app.apply_viewed();
        }
        if app.current().files.generation() == self.generation
            && app.current().git_children(&app.trees) == self.children
        {
            changed |= app.current_mut().set_changes(self.changes);
            app.drop_old_marks();
        }
        changed
    }
}

/// The Git state for the marks in the tree of files, while no other reader
/// brings the same report. It slows down in a worktree where nothing happens.
struct MarksJob(GitJob);

impl Job for MarksJob {
    type Reply = GitUpdate;
    const PACE: Pace = Pace {
        least: Duration::from_secs(3),
        most: Duration::from_secs(20),
    };

    fn urgent(app: &App) -> bool {
        let tree = app.trees.get(app.selected);
        tree.is_some_and(|w| w.changes_requested)
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        if !visible(app, Panel::Files) || GitJob::visible(app).is_some() {
            return None;
        }
        Some(Self(GitJob {
            generation: w.files.generation(),
            root: w.tree.root.clone(),
            children: w.git_children(&app.trees),
            diffs: vec![],
            asked: app.diffs.asked(),
        }))
    }

    fn read(self) -> GitUpdate {
        self.0.read()
    }

    fn apply(reply: GitUpdate, app: &mut App) -> bool {
        GitJob::apply(reply, app)
    }
}

/// Counts the lines of the files in the Changes panel. Git reads the changed
/// files in full for that, which takes seconds when one is very large.
struct CountJob {
    root: PathBuf,
    changes: changes::Report,
}

impl Job for CountJob {
    type Reply = Self;
    const PACE: Pace = Pace::fixed(Duration::from_secs(3));

    fn urgent(app: &App) -> bool {
        let tree = app.trees.get(app.selected);
        tree.is_some_and(|w| w.counts_requested)
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let shown = visible(app, Panel::Changes) && !w.changes.items.is_empty();
        shown.then(|| Self {
            root: w.tree.root.clone(),
            changes: w.changes.clone(),
        })
    }

    fn read(mut self) -> Self {
        self.changes.measure(&self.root);
        self
    }

    fn apply(reply: Self, app: &mut App) -> bool {
        let mut trees = app.trees.iter_mut();
        let Some(w) = trees.find(|w| w.tree.root == reply.root) else {
            return false;
        };
        // A file that came meanwhile is counted next.
        let counted = reply.changes.items.iter().map(|c| &c.key);
        w.counts_requested = !w.changes.items.iter().map(|c| &c.key).eq(counted);
        w.changes.take_counts(&reply.changes)
    }
}

/// Run the Git readers once and wait for them.
#[cfg(test)]
pub fn read_git(app: &mut App) -> bool {
    let changed = GitJob::visible(app).is_some_and(|job| job.read().apply(app));
    changed | CountJob::visible(app).is_some_and(|job| CountJob::apply(job.read(), app))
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
            .insert(0, Passive::File(Box::new(Preview::load(&a, 3).unwrap())));
        app.layout.geometry.panes = vec![pane(0), pane(1)];
        assert!(!FileJob::visible(&app).unwrap().read().apply(&mut app));

        for path in [&a, &b] {
            fs::write(path, "changed\n".repeat(25)).unwrap();
        }
        let update = FileJob::visible(&app).unwrap().read();
        app.current_mut().files.scroll(7);
        app.file_preview(0).unwrap().toggle_wrap();
        app.file_preview(1).unwrap().toggle_wrap();
        assert!(update.apply(&mut app));
        assert_eq!(app.current().files.top(), 7);
        assert!(app.file_preview(0).unwrap().view().wrap);
        assert!(app.file_preview(1).unwrap().view().wrap);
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
        assert!(Preview::changed(&b, app.current().files.preview_known()).is_none());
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
        assert!(app.shown_patch(0).iter().any(|s| s == "+first"));
        assert!(app.shown_patch(1).iter().any(|s| s == "+updated"));
        let stale = read(&app);
        init("gamma");
        app.rediscover().unwrap();
        assert!(!stale.apply(&mut app));
        fs::remove_file(root.join("beta/file")).unwrap();
        assert!(read(&app).apply(&mut app));
        assert_eq!(app.current().changes.groups.len(), 3);
        assert_eq!(app.shown_patch(1), ["No remaining changes"]);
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
        assert!(app.shown_patch(0).iter().any(|line| line == "+next"));
        fs::remove_file(root.join("z")).unwrap();
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert_eq!(app.shown_patch(0), ["No remaining changes"]);
        let stale = GitJob::visible(&app).unwrap().read();
        app.layout.geometry.panes.clear();
        assert!(!stale.apply(&mut app));
        assert!(GitJob::visible(&app).is_none());
    }

    #[test]
    fn the_list_and_the_diffs_do_not_wait_for_the_counts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        crate::testing::git(&root, &["init", "-q"]);
        fs::write(root.join("a"), "one\n").unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        app.current_mut().panel = Panel::Changes;
        app.layout.right = Rect::new(0, 0, 40, 12);
        let lines = |app: &App| {
            let items = app.current().changes.items.iter();
            items.map(|c| c.lines).collect::<Vec<_>>()
        };
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert_eq!(lines(&app), [None]);
        assert!(CountJob::urgent(&app));
        let count = CountJob::visible(&app).unwrap();
        // A file that comes meanwhile is counted at once, not at the next pace.
        fs::write(root.join("b"), "one\ntwo\n").unwrap();
        assert!(GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert!(CountJob::apply(count.read(), &mut app));
        assert_eq!(lines(&app), [Some((1, 0)), None]);
        assert!(CountJob::urgent(&app));
        assert!(CountJob::apply(
            CountJob::visible(&app).unwrap().read(),
            &mut app
        ));
        assert_eq!(lines(&app), [Some((1, 0)), Some((2, 0))]);
        assert!(!CountJob::urgent(&app));
        // A list that is the same leaves the numbers and draws nothing.
        assert!(!GitJob::visible(&app).unwrap().read().apply(&mut app));
        assert_eq!(lines(&app), [Some((1, 0)), Some((2, 0))]);
    }
}
