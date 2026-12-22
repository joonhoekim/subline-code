//! Present one Git report in either order without changing its diff keys.
use super::{Change, Kind, Report, filter::Words};
use crate::workspace::Worktree;
use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
pub enum Fold {
    Section(Kind, PathBuf),
    Directory(Kind, PathBuf),
}

// Group siblings like Files, with directories before files at every level.
fn tree_order(left: &Path, right: &Path) -> Ordering {
    let (mut a, mut b) = (left.components(), right.components());
    while let (Some(x), Some(y)) = (a.next(), b.next()) {
        let order = a
            .as_path()
            .as_os_str()
            .is_empty()
            .cmp(&b.as_path().as_os_str().is_empty())
            .then_with(|| x.cmp(&y));
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

pub enum Node {
    Repo(usize),
    Section(usize),
    Directory(PathBuf),
    File,
}

pub struct Row {
    pub node: Node,
    pub parent: Option<usize>,
    pub folded: bool,
    // Original report index, or a representative file for a folded branch.
    pub index: usize,
    last_child: Option<usize>,
}

const NOWHERE: usize = usize::MAX;

#[derive(Default)]
pub struct Rows {
    pub lines: Vec<Row>,
    // A hidden file points at the outermost folded ancestor.
    positions: Vec<usize>,
}

impl Rows {
    fn push(&mut self, node: Node, index: usize, parent: Option<usize>, folded: bool) -> usize {
        let line = self.lines.len();
        if let Some(p) = parent {
            self.lines[p].last_child = Some(line);
        }
        self.lines.push(Row {
            node,
            parent,
            folded,
            index,
            last_child: None,
        });
        line
    }

    fn build(
        report: &Report,
        tree: bool,
        repos: &HashSet<PathBuf>,
        folds: &BTreeSet<Fold>,
        words: &Words,
    ) -> Self {
        let mut rows = Self {
            positions: vec![NOWHERE; report.items.len()],
            ..Default::default()
        };
        for i in 0..report.groups.len().max(1) {
            let (range, root, parent) = if let Some(group) = report.groups.get(i) {
                let mut items = report.items[group.range.clone()].iter();
                if !words.is_empty() && !items.any(|c| words.has(c)) {
                    continue;
                }
                let folded = !group.range.is_empty() && repos.contains(&group.dir);
                let line = rows.push(Node::Repo(i), group.range.start, None, folded);
                if folded {
                    rows.positions[group.range.clone()].fill(line);
                    continue;
                }
                (group.range.clone(), group.dir.as_path(), Some(line))
            } else {
                (0..report.items.len(), Path::new(""), None)
            };
            for files in report.sections(range) {
                let mut files: Vec<_> = files.collect();
                files.retain(|&i| words.has(&report.items[i]));
                let Some(&first) = files.first() else {
                    continue;
                };
                let kind = report.items[first].key.kind;
                let folded = folds.contains(&Fold::Section(kind, root.into()));
                let section = rows.push(Node::Section(files.len()), first, parent, folded);
                if folded {
                    files.iter().for_each(|&i| rows.positions[i] = section);
                } else if tree {
                    rows.add_tree(report, section, root, files, folds);
                } else {
                    for index in files {
                        rows.positions[index] = rows.push(Node::File, index, Some(section), false);
                    }
                }
            }
        }
        rows
    }

    fn add_tree(
        &mut self,
        report: &Report,
        section: usize,
        root: &Path,
        mut order: Vec<usize>,
        folds: &BTreeSet<Fold>,
    ) {
        // Git can return tracked and untracked files from the same directory
        // in separate batches. Path ordering keeps each subtree contiguous.
        order.sort_by(|&a, &b| tree_order(&report.items[a].key.path, &report.items[b].key.path));
        let mut parent = section;
        for index in order {
            let key = &report.items[index].key;
            let mut dir = root;
            while let Node::Directory(path) = &self.lines[parent].node {
                if key.path.parent().is_some_and(|p| p.starts_with(path)) {
                    dir = path;
                    break;
                }
                parent = self.lines[parent].parent.unwrap();
            }
            if !self.lines[parent].folded {
                let mut prefix = dir.to_owned();
                let suffix = key.path.strip_prefix(dir).expect("path within checkout");
                for part in suffix.parent().unwrap_or(Path::new("")).components() {
                    prefix.push(part);
                    let folded = folds.contains(&Fold::Directory(key.kind, prefix.clone()));
                    parent =
                        self.push(Node::Directory(prefix.clone()), index, Some(parent), folded);
                    if folded {
                        break;
                    }
                }
            }
            self.positions[index] = if self.lines[parent].folded {
                parent
            } else {
                self.push(Node::File, index, Some(parent), false)
            };
        }
    }

    /// The line that shows an entry. None when a filter hides it.
    pub fn selected(&self, index: usize) -> Option<usize> {
        self.positions.get(index).copied().filter(|&l| l != NOWHERE)
    }

    pub fn guides(&self, mut line: usize, width: u16) -> String {
        let mut levels = Vec::new();
        while let Some(parent) = self.lines[line].parent {
            if matches!(self.lines[parent].node, Node::Repo(_)) {
                break;
            }
            levels.push(self.lines[parent].last_child != Some(line));
            line = parent;
        }
        levels.reverse();
        crate::tree::guides(&levels, width)
    }

    /// The report's group a line belongs to.
    pub fn repo(&self, mut line: usize) -> Option<usize> {
        while let Some(parent) = self.lines[line].parent {
            line = parent;
        }
        match self.lines[line].node {
            Node::Repo(i) => Some(i),
            _ => None,
        }
    }
}

impl Worktree {
    pub fn change_rows(&self) -> &Rows {
        self.change_rows.get_or_init(|| {
            Rows::build(
                &self.changes,
                self.change_tree,
                &self.folded_changes,
                &self.change_folds,
                &self.change_filter.words(),
            )
        })
    }

    /// The shown entries of the section with this heading.
    pub fn section_items(&self, line: usize) -> impl Iterator<Item = &Change> {
        let rows = self.change_rows();
        let row = &rows.lines[line];
        let kind = self.changes.items[row.index].key.kind;
        let end = match rows.repo(line) {
            Some(i) => self.changes.groups[i].range.end,
            None => self.changes.items.len(),
        };
        let items = self.changes.items[row.index..end].iter().enumerate();
        items
            .take_while(move |(_, c)| c.key.kind == kind)
            .filter(move |(i, _)| rows.selected(row.index + i).is_some())
            .map(|(_, c)| c)
    }

    /// Build the list again after the filter changed.
    pub fn filter_changes(&mut self) {
        self.change_rows.take();
        self.select_shown();
        self.change_view.follow();
    }

    /// Move a selection that the filter hides to the nearest shown entry.
    pub fn select_shown(&mut self) {
        let rows = self.change_rows();
        let shown = |i: &usize| rows.selected(*i).is_some();
        if !shown(&self.change) {
            let mut after = self.change..self.changes.items.len();
            let next = after
                .find(shown)
                .or_else(|| (0..self.change).rev().find(shown));
            self.change = next.unwrap_or(self.change);
        }
    }

    pub fn set_change_tree(&mut self, tree: bool) {
        if self.change_tree != tree {
            self.change_tree = tree;
            self.change_rows.take();
            self.change_view.follow();
        }
    }

    pub fn toggle_changes(&mut self, line: usize) {
        let rows = self.change_rows();
        let Some(row) = rows.lines.get(line) else {
            return;
        };
        let closing = !row.folded;
        match &row.node {
            Node::Repo(i) => {
                let group = &self.changes.groups[*i];
                if group.range.is_empty() {
                    return;
                }
                if closing {
                    self.folded_changes.insert(group.dir.clone());
                } else {
                    self.folded_changes.remove(&group.dir);
                }
            }
            Node::Section(_) | Node::Directory(_) => {
                let kind = self.changes.items[row.index].key.kind;
                let fold = if let Node::Directory(path) = &row.node {
                    Fold::Directory(kind, path.clone())
                } else {
                    let root = rows
                        .repo(line)
                        .map(|i| self.changes.groups[i].dir.clone())
                        .unwrap_or_default();
                    Fold::Section(kind, root)
                };
                if closing {
                    self.change_folds.insert(fold);
                } else {
                    self.change_folds.remove(&fold);
                }
            }
            Node::File => return,
        }
        self.change_rows.take();
        if closing && line < self.change_view.first() {
            self.change_view.restore(line);
        }
    }

    pub fn fold_change_parent(&mut self) {
        let rows = self.change_rows();
        if let Some(line) = rows.selected(self.change)
            && let Some(parent) = rows.lines[line].parent
        {
            self.change_view.follow();
            self.toggle_changes(parent);
        }
    }

    pub fn move_change(&mut self, delta: i32) {
        let rows = self.change_rows();
        let Some(line) = rows.selected(self.change) else {
            return;
        };
        let selectable = |r: &&Row| r.folded || matches!(r.node, Node::File);
        let next = if delta < 0 {
            rows.lines[..line].iter().rev().find(selectable)
        } else {
            rows.lines[line + 1..].iter().find(selectable)
        };
        if let Some(row) = next {
            self.change = row.index;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::{Key, filter::Filter};
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn grouped_paths_keep_git_indices_even_when_lossy_names_match() {
        let paths = [
            b"a.txt".as_slice(),
            b"src/z/file",
            b"src/a\xff/test",
            b"README",
            b"src/a\xfe/test",
            b"src/z/added",
            b"src/old",
        ];
        let report = Report {
            items: paths
                .iter()
                .map(|path| Change {
                    key: Key {
                        path: std::ffi::OsStr::from_bytes(path).into(),
                        kind: Kind::Changes,
                    },
                    status: "D".to_owned(),
                    from: None,
                    lines: None,
                    comparison: None,
                })
                .collect(),
            ..Default::default()
        };
        let rows = Rows::build(
            &report,
            true,
            &HashSet::new(),
            &BTreeSet::new(),
            &Filter::default().words(),
        );
        let files: Vec<_> = rows
            .lines
            .iter()
            .filter(|r| matches!(r.node, Node::File))
            .map(|r| r.index)
            .collect();
        assert_eq!(files, [4, 2, 5, 1, 6, 3, 0]);
        assert_eq!(rows.guides(rows.selected(5).unwrap(), 10), "││├");
        assert_eq!(rows.guides(rows.selected(1).unwrap(), 10), "││└");
        let folded = Fold::Directory(
            Kind::Changes,
            report.items[2].key.path.parent().unwrap().into(),
        );
        let rows = Rows::build(
            &report,
            true,
            &HashSet::new(),
            &BTreeSet::from([folded]),
            &Filter::default().words(),
        );
        assert!(rows.lines[rows.selected(2).unwrap()].folded);
        assert!(!rows.lines[rows.selected(4).unwrap()].folded);
    }
}
