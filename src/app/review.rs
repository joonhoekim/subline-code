//! Reading diffs and writing notes: moving through a diff, folding, the
//! "viewed" marks and the dialogs around them.
use super::*;

use crate::{
    changes::{
        Key as Changed,
        load::{Scope, Set, Target},
        patch::File as Changes,
        view::Node,
    },
    diff::{Go, Reach, Row, SPLIT_WIDTH, Spot, View, outline, scope},
    files::Preview,
    notes::{Note, Side, form, list, store::Op},
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReviewAction {
    /// Choose a section, the branch or a commit to review.
    Choose,
    /// Everything in the section of a line in the Changes panel.
    Section(usize),
    /// From the diff of one file to its whole section.
    All(usize),
    Focus,
    /// Drop the selection, or give the keyboard back to the window.
    Leave,
    /// Put the cursor on a drawn row of a tab.
    Point(usize, usize, Side),
    Step(i32, bool),
    Page(i32),
    /// The first or the last row.
    End(bool),
    Side(Side),
    Enter,
    NextFile(i32),
    NextChange(i32),
    Fold(usize, usize),
    FoldHere,
    FoldAll(usize),
    Viewed(usize, usize),
    ViewedHere,
    Wrap(usize),
    Split(usize),
    Pan(usize, i32),
    /// Show or hide changes that are only white space.
    Space(usize),
    /// Unchanged lines above a hunk of a file, or below its last one.
    Unfold(usize, usize, usize, Reach),
    /// The whole file at the cursor, or only its changes.
    Whole(usize),
    /// How the diff is shown, as a list.
    Look(usize),
    Outline(usize),
    Copy(usize),
    /// All actions of a diff, for the pointer.
    Menu(usize),
    /// A new note, in a diff or a file.
    Note(usize),
    AllNotes,
    Edit(u64),
    Resolve(u64),
    Delete(u64),
    // The dialogs that offer these handle them.
    Pick(usize),
    Lines,
    Text,
    Notes(list::Choice),
}

/// The active tab, when it shows a diff.
fn diff(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    w.active.filter(|&i| w.tabs[i].page.target().is_some())
}

/// The active diff, while its cursor has the keyboard.
fn reading(app: &App) -> Option<usize> {
    diff(app).filter(|_| app.reading())
}

fn file(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    w.active
        .filter(|&i| matches!(w.tabs[i].page, Page::File(_)))
}

fn act(app: &App, action: ReviewAction) -> Option<Action> {
    reading(app).map(|_| Action::Review(action))
}

fn on_diff(app: &App, action: ReviewAction) -> Option<Action> {
    diff(app).map(|_| Action::Review(action))
}

/// A command of the diff with one key.
macro_rules! command {
    ($const:ident, $id:expr, $name:expr, $place:ident, $binding:expr, $help:expr, $action:expr, $available:expr) => {
        pub const $const: Command = Command {
            id: $id,
            name: $name,
            place: Place::$place,
            bindings: &[$binding],
            help: $help,
            action: $action,
            available: $available,
        };
    };
}

fn split(app: &App) -> bool {
    diff(app)
        .and_then(|i| app.view(i))
        .is_some_and(View::is_split)
}
fn combined(app: &App) -> bool {
    diff(app)
        .and_then(|i| app.view(i))
        .is_some_and(|v| !v.single())
}

command!(
    UP,
    "diff.up",
    "Up in the diff",
    Diff,
    Binding::new(Key::Up),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Step(-1, false)),
    |app| reading(app).is_some()
);
command!(
    DOWN,
    "diff.down",
    "Down in the diff",
    Diff,
    Binding::new(Key::Down),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Step(1, false)),
    |app| reading(app).is_some()
);
command!(
    SELECT_UP,
    "diff.select-up",
    "Select lines up",
    Diff,
    alt_key(Key::Up, KeyModifiers::SHIFT),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Step(-1, true)),
    |app| reading(app).is_some()
);
command!(
    SELECT_DOWN,
    "diff.select-down",
    "Select lines down",
    Diff,
    alt_key(Key::Down, KeyModifiers::SHIFT),
    HelpRow::Row(
        &["diff.select-up", "diff.select-down"],
        "Select lines in a file or diff"
    ),
    |app| act(app, ReviewAction::Step(1, true)),
    |app| reading(app).is_some()
);
command!(
    PAGE_UP,
    "diff.page-up",
    "Page up",
    Diff,
    Binding::new(Key::PageUp),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Page(-1)),
    |_| false
);
command!(
    PAGE_DOWN,
    "diff.page-down",
    "Page down",
    Diff,
    Binding::new(Key::PageDown),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Page(1)),
    |_| false
);
command!(
    START,
    "diff.start",
    "Start of the diff",
    Diff,
    Binding::new(Key::Home),
    HelpRow::Row(&["diff.start", "diff.end"], "Start / end of the diff"),
    |app| on_diff(app, ReviewAction::End(false)),
    |_| false
);
command!(
    END,
    "diff.end",
    "End of the diff",
    Diff,
    Binding::new(Key::End),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::End(true)),
    |_| false
);
command!(
    OLD_SIDE,
    "diff.old-side",
    "Old side",
    Diff,
    Binding::new(Key::Left),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Side(Side::Old)).filter(|_| split(app)),
    |_| false
);
command!(
    NEW_SIDE,
    "diff.new-side",
    "New side",
    Diff,
    Binding::new(Key::Right),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Side(Side::New)).filter(|_| split(app)),
    |_| false
);
command!(
    ENTER,
    "diff.enter",
    "Read the diff",
    Diff,
    Binding::new(Key::Enter),
    HelpRow::Row(
        &["diff.enter"],
        "In a diff: move by line, then fold / edit note"
    ),
    |app| {
        let action = if app.reading() {
            ReviewAction::Enter
        } else {
            ReviewAction::Focus
        };
        on_diff(app, action).filter(|_| !app.focus_right)
    },
    |_| false
);
command!(
    LEAVE,
    "diff.leave",
    "Leave the diff",
    Diff,
    Binding::new(Key::Esc),
    HelpRow::Shared,
    |app| act(app, ReviewAction::Leave),
    |_| false
);
command!(
    CHOOSE,
    "diff.choose",
    "Review all changes…",
    Window,
    char('A'),
    HelpRow::Row(&["diff.choose"], "Review a section, the branch or a commit"),
    |_| Some(Action::Review(ReviewAction::Choose)),
    |_| true
);
command!(
    NEXT_FILE,
    "diff.next-file",
    "Next file",
    Diff,
    char('}'),
    HelpRow::Row(
        &[
            "diff.previous-file",
            "diff.next-file",
            "diff.previous-change",
            "diff.next-change"
        ],
        "Previous, next file / change in a diff"
    ),
    |app| on_diff(app, ReviewAction::NextFile(1)),
    combined
);
command!(
    PREVIOUS_FILE,
    "diff.previous-file",
    "Previous file",
    Diff,
    char('{'),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::NextFile(-1)),
    combined
);
command!(
    NEXT_CHANGE,
    "diff.next-change",
    "Next change",
    Diff,
    char('>'),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::NextChange(1)),
    |app| diff(app).is_some()
);
command!(
    PREVIOUS_CHANGE,
    "diff.previous-change",
    "Previous change",
    Diff,
    char('<'),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::NextChange(-1)),
    |app| diff(app).is_some()
);
command!(
    OUTLINE,
    "diff.outline",
    "Go to file…",
    Diff,
    char('y'),
    HelpRow::Row(
        &["diff.outline", "diff.fold", "diff.viewed"],
        "Diff files / fold / mark viewed"
    ),
    |app| diff(app).map(|i| Action::Review(ReviewAction::Outline(i))),
    combined
);
command!(
    FOLD,
    "diff.fold",
    "Fold file",
    Diff,
    char('z'),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::FoldHere),
    combined
);
command!(
    VIEWED,
    "diff.viewed",
    "Mark file as viewed",
    Diff,
    char('m'),
    HelpRow::Shared,
    |app| on_diff(app, ReviewAction::ViewedHere),
    combined
);
command!(
    SPLIT,
    "diff.split",
    "Side by side",
    Diff,
    char('d'),
    HelpRow::Row(&["diff.split"], "Diff side by side / unified"),
    |app| diff(app).map(|i| Action::Review(ReviewAction::Split(i))),
    |app| diff(app).is_some()
);
pub const SPACE: Command = Command {
    id: "diff.space",
    name: "Hide white space changes",
    place: Place::Diff,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| diff(app).map(|i| Action::Review(ReviewAction::Space(i))),
    available: |app| diff(app).is_some(),
};
command!(
    WHOLE,
    "diff.whole",
    "Show the whole file",
    Diff,
    char('Z'),
    HelpRow::Row(
        &["diff.whole"],
        "Show the whole file in a diff / only changes"
    ),
    |app| diff(app).map(|i| Action::Review(ReviewAction::Whole(i))),
    |app| diff(app).is_some()
);
pub const WRAP: Command = Command {
    id: "diff.wrap",
    name: "Toggle word wrap",
    place: Place::Diff,
    bindings: &[ctrl('g').once()],
    help: HelpRow::Shared,
    action: |app| diff(app).map(|i| Action::Review(ReviewAction::Wrap(i))),
    available: |app| diff(app).is_some(),
};
command!(
    PAN_LEFT,
    "diff.pan-left",
    "Pan diff left",
    Diff,
    alt_key(Key::Left, KeyModifiers::CONTROL),
    HelpRow::Shared,
    |app| diff(app).map(|i| Action::Review(ReviewAction::Pan(i, -8))),
    |_| false
);
command!(
    PAN_RIGHT,
    "diff.pan-right",
    "Pan diff right",
    Diff,
    alt_key(Key::Right, KeyModifiers::CONTROL),
    HelpRow::Shared,
    |app| diff(app).map(|i| Action::Review(ReviewAction::Pan(i, 8))),
    |_| false
);
command!(
    NOTE,
    "diff.note",
    "Add note…",
    Window,
    char('C'),
    HelpRow::Row(
        &["diff.note", "diff.notes"],
        "Add a review note / all notes"
    ),
    |app| {
        let tab = diff(app).or_else(|| file(app))?;
        Some(Action::Review(ReviewAction::Note(tab)))
    },
    |app| diff(app).or_else(|| file(app)).is_some()
);
command!(
    NOTES,
    "diff.notes",
    "Review notes…",
    Window,
    char('N'),
    HelpRow::Shared,
    |_| Some(Action::Review(ReviewAction::AllNotes)),
    |_| true
);

impl ReviewAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(
            self,
            Self::Choose
                | Self::AllNotes
                | Self::FoldAll(_)
                | Self::Viewed(..)
                | Self::Wrap(_)
                | Self::Split(_)
                | Self::Space(_)
                | Self::Unfold(..)
                | Self::Whole(_)
                | Self::Look(_)
                | Self::Pan(..)
                | Self::Outline(_)
                | Self::Menu(_)
                | Self::Edit(_)
                | Self::Resolve(_)
                | Self::Delete(_)
        )
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let active = diff(app);
        match self {
            Self::Choose => {
                let dialog = scope::Scopes::new(app);
                app.overlay.open(dialog);
            }
            Self::Section(line) => {
                if let Some(scope) = app.section(line) {
                    app.open_review(scope)?;
                }
            }
            Self::All(tab) => {
                let page = app.current().tabs.get(tab).map(|t| &t.page);
                if let Some(Page::Diff(key)) = page {
                    let (scope, path) = (app.scope_of(key), key.path.clone());
                    app.diffs.go = Some((Target::All(scope.clone()), Go::File(path)));
                    app.open_review(scope)?;
                }
            }
            Self::Focus => app.read_diff(),
            Self::Leave => {
                let selected = active.and_then(|i| app.view(i));
                if !selected.is_some_and(View::clear_selection) {
                    app.diffs.focus = false;
                }
            }
            Self::Point(tab, row, side) => {
                app.activate(tab)?;
                app.read_diff();
                app.look(Some(tab), |view| view.point(row, Some(side), false));
            }
            Self::Step(delta, extend) => app.look(active, |view| view.step(delta, extend)),
            Self::Page(delta) => app.look(active, |view| view.page(delta)),
            Self::End(end) => app.look(active, |view| view.end(end)),
            Self::Side(side) => app.look(active, |view| view.set_side(side)),
            Self::Enter => {
                let at = active.and_then(|i| app.view(i)).map(View::cursor);
                match at {
                    Some(Spot::Note(_, id)) => app.edit_note(id),
                    Some(Spot::File(file)) => app.change_view(active, |v| v.fold(file, None)),
                    Some(Spot::Hunk(file, hunk)) if app.has_gap(active, file, hunk) => {
                        app.unfold(active, file, hunk, Reach::Up)
                    }
                    Some(Spot::Below(file)) => {
                        let view = active.and_then(|i| app.view(i)).and_then(View::document);
                        let hunks = view.and_then(|d| Some(d.files().get(file)?.hunks.len()));
                        app.unfold(active, file, hunks.unwrap_or(0), Reach::Down);
                    }
                    _ => app.look(active, |view| view.step(1, false)),
                }
            }
            Self::NextFile(delta) => app.look(active, |view| {
                view.next_file(delta);
            }),
            Self::NextChange(delta) => app.look(active, |view| {
                view.next_change(delta);
            }),
            Self::Fold(tab, file) => {
                app.activate(tab)?;
                app.read_diff();
                app.change_view(Some(tab), |view| {
                    view.go_to(Spot::File(file));
                    view.fold(file, None);
                });
            }
            Self::FoldHere => {
                let file = active.and_then(|i| app.view(i)).and_then(View::file);
                if let Some(file) = file {
                    app.change_view(active, |view| view.fold(file, None));
                }
            }
            Self::FoldAll(tab) => app.change_view(Some(tab), View::fold_all),
            Self::Viewed(tab, file) => app.toggle_viewed(tab, file),
            Self::ViewedHere => {
                let here = active.and_then(|i| Some((i, app.view(i)?.file()?)));
                if let Some((tab, file)) = here {
                    app.toggle_viewed(tab, file);
                }
            }
            Self::Wrap(tab) => {
                let view = &mut app.current_mut().tabs[tab].text_view;
                (view.wrap, view.left) = (!view.wrap, 0);
            }
            Self::Split(tab) => {
                let view = &mut app.current_mut().tabs[tab].text_view;
                (view.split, view.left) = (!view.split, 0);
                let on = view.split;
                let mut panes = app.layout.geometry.panes.iter();
                let pane = panes.find(|p| p.tab == tab);
                if on && pane.is_some_and(|p| p.body().width < SPLIT_WIDTH) {
                    return Err(format!(
                        "Side by side starts at {SPLIT_WIDTH} columns. {} gives the tab more room.",
                        command::view::SIDEBAR
                            .shortcut()
                            .keys()
                            .as_deref()
                            .unwrap_or("Hiding the sidebar")
                    ));
                }
            }
            Self::Space(tab) => {
                let view = &mut app.current_mut().tabs[tab].text_view;
                view.hide_space = !view.hide_space;
                app.diffs.request();
            }
            Self::Unfold(tab, file, hunk, reach) => app.unfold(Some(tab), file, hunk, reach),
            Self::Whole(tab) => {
                let file = app.view(tab).and_then(View::file);
                let file = file.ok_or("Move to a file first")?;
                app.change_view(Some(tab), |view| view.toggle_whole(file));
                app.diffs.request();
            }
            Self::Look(tab) => {
                let dialog = app.look_dialog(tab);
                app.overlay.open(dialog);
            }
            Self::Pan(tab, delta) => {
                let last = app.view(tab).map_or(0, View::max_left);
                let view = &mut app.current_mut().tabs[tab].text_view;
                view.left = view.left.saturating_add_signed(delta as isize).min(last);
            }
            Self::Outline(tab) => {
                app.activate(tab)?;
                let scope = app.scope_at(tab);
                if let Some(document) = app.view(tab).and_then(View::document) {
                    let dialog = outline::Files::new(document, scope, app.book());
                    app.overlay.open(dialog);
                }
            }
            Self::Copy(tab) => {
                let place = app.view(tab).and_then(View::place);
                let place = place.ok_or("Select lines of code first")?;
                context_menu::copy_bytes(place.code.join("\n").as_bytes())?;
            }
            Self::Menu(tab) => {
                let mut targets = app.layout.targets.iter();
                let button = targets.rfind(|(_, a)| *a == Action::Review(Self::Menu(tab)));
                if let Some(origin) = button.map(|(area, _)| area.as_position()) {
                    app.open_menu(origin);
                }
            }
            Self::Note(tab) => app.add_note(tab)?,
            Self::AllNotes => {
                let dialog = list::Dialog::new(app);
                app.overlay.open(dialog);
            }
            Self::Edit(id) => app.edit_note(id),
            Self::Resolve(id) => {
                let open = app.book().note(id).is_some_and(|n| !n.resolved);
                app.save_note(Op::Resolve(vec![id], open));
            }
            Self::Delete(id) => {
                let ask = list::ask_to_delete(app, vec![id], false);
                app.overlay.open(ask);
            }
            Self::Pick(_) | Self::Lines | Self::Text | Self::Notes(_) => {}
        }
        Ok(())
    }
}

impl App {
    /// Whether the keyboard moves the cursor of the active diff.
    pub fn reading(&self) -> bool {
        self.diffs.focus && !self.focus_right && !self.attached
    }

    fn read_diff(&mut self) {
        self.focus_right = false;
        self.diffs.focus = true;
    }

    pub fn view(&self, tab: usize) -> Option<&View> {
        let w = self.trees.get(self.selected)?;
        let target = w.tabs.get(tab)?.page.target()?;
        self.diffs.get(&w.tree.root, &target)
    }

    /// Move in a diff, and remember where that is for the next start.
    pub fn look(&mut self, tab: Option<usize>, look: impl FnOnce(&View)) {
        let Some((tab, top)) = tab.and_then(|tab| {
            let view = self.view(tab)?;
            look(view);
            Some((tab, view.top_row()))
        }) else {
            return;
        };
        self.current_mut().tabs[tab].top = top;
    }

    fn change_view(&mut self, tab: Option<usize>, change: impl FnOnce(&mut View)) {
        let w = &self.trees[self.selected];
        let target = tab.and_then(|tab| w.tabs.get(tab)?.page.target());
        if let Some(target) = target
            && let Some(view) = self.diffs.get_mut(&w.tree.root, &target)
        {
            change(view);
        }
    }

    fn has_gap(&self, tab: Option<usize>, file: usize, hunk: usize) -> bool {
        let document = tab.and_then(|i| self.view(i)).and_then(View::document);
        let file = document.and_then(|d| d.files().get(file));
        file.is_some_and(|f| f.hunks.len() > hunk && f.above(hunk) > 0)
    }

    fn unfold(&mut self, tab: Option<usize>, file: usize, hunk: usize, reach: Reach) {
        self.change_view(tab, |view| view.unfold(file, hunk, reach));
        self.diffs.request();
    }

    /// The ways to show a diff, with what each choice would do.
    fn look_dialog(&self, tab: usize) -> outline::Files {
        let text = self.current().tabs[tab].text_view;
        let view = self.view(tab);
        let whole = view.is_some_and(|v| v.file().is_some_and(|f| v.is_whole(f)));
        let pick = |on: bool, yes: &str, no: &str| if on { yes } else { no }.to_owned();
        let rows = vec![
            pick(text.split, "Unified", SPLIT.name),
            pick(text.wrap, "Do not wrap", "Wrap lines"),
            pick(text.hide_space, "Show white space changes", SPACE.name),
            pick(whole, "Show only the changes of this file", WHOLE.name),
        ];
        outline::Files::choose("Diff view", rows, move |app, row| {
            let action = [
                ReviewAction::Split,
                ReviewAction::Wrap,
                ReviewAction::Space,
                ReviewAction::Whole,
            ][row](tab);
            action.run(app)?;
            Ok(true)
        })
    }

    /// Bring a tab of a pane to the front without losing the keyboard.
    fn activate(&mut self, tab: usize) -> Result<(), String> {
        if self.current().active == Some(tab) || tab >= self.current().tabs.len() {
            return Ok(());
        }
        self.remember();
        self.current_mut().select(tab);
        self.load()
    }

    pub fn open_review(&mut self, scope: Scope) -> Result<(), String> {
        self.remember();
        self.open_page(Page::Review(scope));
        self.read_diff();
        self.load()
    }

    pub fn show_in_diff(&mut self, path: &Path) -> Result<(), String> {
        let tab = diff(self);
        self.read_diff();
        if !tab
            .and_then(|i| self.view(i))
            .is_some_and(|v| v.show_file(path))
        {
            return Err("The file has no changes any more".into());
        }
        self.look(tab, |_| {});
        Ok(())
    }

    fn scope_at(&self, tab: usize) -> Option<&Scope> {
        match &self.current().tabs.get(tab)?.page {
            Page::Review(scope) => Some(scope),
            _ => None,
        }
    }

    fn scope_of(&self, key: &Changed) -> Scope {
        let groups = &self.current().changes.groups;
        let group = groups.iter().find(|g| key.path.starts_with(&g.dir));
        Scope {
            dir: group.map(|g| g.dir.clone()).unwrap_or_default(),
            set: Set::of(key.kind),
        }
    }

    /// The section of a heading in the Changes panel.
    pub fn section(&self, line: usize) -> Option<Scope> {
        let w = self.current();
        let row = w.change_rows().lines.get(line)?;
        matches!(row.node, Node::Section(_))
            .then(|| Some(self.scope_of(&w.changes.items.get(row.index)?.key)))?
    }

    fn toggle_viewed(&mut self, tab: usize, file: usize) {
        let (Some(scope), Some(document)) = (
            self.scope_at(tab).cloned(),
            self.view(tab).and_then(View::document),
        ) else {
            return;
        };
        let Some(Changes { path, hash, .. }) = document.files().get(file) else {
            return;
        };
        let viewed = self.book().viewed(&scope, path) == Some(*hash);
        let op = Op::Viewed(scope, path.clone(), (!viewed).then_some(*hash));
        self.save_note(op);
    }

    fn add_note(&mut self, tab: usize) -> Result<(), String> {
        let root = self.current().tree.root.clone();
        let page = self.current().tabs.get(tab).map(|t| t.page.clone());
        let form = match page {
            Some(Page::File(path)) => {
                self.remember();
                let top = self.current().tabs[tab].top;
                let file = self.file_preview(tab);
                if file.is_some_and(|f| f.picture().is_some()) {
                    return Err("A picture has no lines to note".into());
                }
                let lines = file.map_or(top..=top, Preview::chosen_lines);
                let path = path.strip_prefix(&root);
                let path = path.map_err(|_| "Notes belong to files of the worktree")?;
                form::Form::file(
                    root.clone(),
                    path.into(),
                    lines.start() + 1..=lines.end() + 1,
                )
            }
            _ => {
                let Some(place) = self.view(tab).and_then(View::place) else {
                    self.read_diff();
                    let key = NOTE.key();
                    return Err(format!("Choose a line with ↑ ↓ or a click, then {key}"));
                };
                if place.path.is_absolute() {
                    return Err("Notes belong to files of the worktree".into());
                }
                form::Form::code(root, place)
            }
        };
        self.overlay.open(form);
        Ok(())
    }

    fn edit_note(&mut self, id: u64) {
        if let Some(note) = self.book().note(id) {
            let form = form::Form::edit(self.current().tree.root.clone(), note);
            self.overlay.open(form);
        }
    }

    /// Go to a note: in the diff on screen, in the diff of its file, or in
    /// the file when it has no changes.
    pub fn show_note(&mut self, note: &Note) -> Result<(), String> {
        let id = note.id;
        let book = self.book().clone();
        let tab = diff(self);
        if tab
            .and_then(|i| self.view(i))
            .is_some_and(|v| v.show_note(id, &book))
        {
            self.read_diff();
            self.look(tab, |_| {});
            return Ok(());
        }
        let mut items = self.current().changes.items.iter();
        if let Some(change) =
            items.find(|c| c.key.path == note.path || c.from.as_ref() == Some(&note.path))
        {
            let page = Page::Diff(change.key.clone());
            let target = page.target().unwrap();
            self.remember();
            self.open_page(page);
            let w = self.current();
            let view = self.diffs.get(&w.tree.root, &target);
            if !view.is_some_and(|v| v.show_note(id, &book)) {
                self.diffs.go = Some((target, Go::Note(id)));
            }
            self.read_diff();
            return self.load();
        }
        let path = self.current().tree.root.join(&note.path);
        if note.side == Side::Old || !path.is_file() {
            return Err("The code of this note is not in the current changes".into());
        }
        let line = (note.line as usize).saturating_sub(1);
        self.open_file(&path, Some(crate::files::Place::line(line)))
    }

    /// Fold what is marked as viewed, and open it again once it changed.
    pub fn apply_viewed(&mut self) {
        let Some(w) = self.trees.get(self.selected) else {
            return;
        };
        let book = self.notes.book(&w.tree.root).clone();
        for tab in &w.tabs {
            if let Page::Review(scope) = &tab.page
                && let Some(view) = self
                    .diffs
                    .get_mut(&w.tree.root, &Target::All(scope.clone()))
            {
                view.apply_viewed(|path| book.viewed(scope, path));
            }
        }
    }

    /// What the menu of a diff offers, at a row or for the whole tab.
    pub fn diff_menu(&self, tab: usize, row: Option<usize>) -> Vec<(&'static str, Action)> {
        use ReviewAction::{
            All, AllNotes, Copy, Delete, Edit, FoldAll, Look, Note, Outline, Resolve, Viewed,
        };
        let Some(view) = self.view(tab) else {
            return vec![];
        };
        let rows = view.drawn();
        let at = row.and_then(|row| rows.list.get(row));
        let mut items = vec![];
        let mut code = false;
        let mut add = |name, action| items.push((name, Action::Review(action)));
        if let Some(Row::Spot(Spot::Note(_, id))) = at {
            let open = self.book().note(*id).is_some_and(|n| !n.resolved);
            add("Edit note…", Edit(*id));
            add(
                if open { "Resolve note" } else { "Reopen note" },
                Resolve(*id),
            );
            add("Delete note…", Delete(*id));
        } else if at.is_none_or(|row| row.line(Side::New).is_some()) {
            add(NOTE.name, Note(tab));
            add("Copy lines", Copy(tab));
            code = true;
            // The smallest window has no room for one more in the whole menu.
            if row.is_some() || self.layout.screen.height > 10 {
                let send = Action::Selection(SelectionAction::Send(tab));
                items.push((selection::SEND.name, send));
            }
        }
        let mut add = |name, action| items.push((name, Action::Review(action)));
        add(NOTES.name, AllNotes);
        if view.single() {
            add("Review whole section", All(tab));
        } else {
            let marks = self.scope_at(tab).is_some();
            let file = at.map_or_else(|| view.file(), |row| row.file());
            if let Some(file) = file.filter(|_| marks) {
                add("Toggle viewed", Viewed(tab, file));
            }
            add(OUTLINE.name, Outline(tab));
            add("Fold or open all files", FoldAll(tab));
        }
        // The smallest window has room for eight.
        if row.is_none() {
            add("Diff view…", Look(tab));
        }
        let local = self.trees[self.selected].tabs[tab]
            .page
            .target()
            .is_some_and(|t| !t.is_pull());
        if code && local {
            let blame = Action::Blame(BlameAction::Tab(tab));
            items.push((command::blame::SHOW.name, blame));
        }
        items
    }

    /// The cursor goes where a menu opens, unless that is inside a selection.
    pub fn point_for_menu(&mut self, at: ratatui::layout::Position) {
        let action = self.layout.hit(at);
        if let Some(row @ Action::History(HistoryAction::Row(_))) = action {
            let _ = self.act(row);
        }
        if let Some(Action::Review(ReviewAction::Point(tab, row, side))) = action {
            self.look(Some(tab), |view| {
                if !view.selects(row) {
                    view.point(row, Some(side), false);
                }
            });
        } else if self.layout.hit(at).is_none()
            && let Some(tab) = self.file_at(at)
        {
            self.adjust_file(tab, |file| file.point_at(at));
        }
    }
}

#[cfg(test)]
mod tests;
