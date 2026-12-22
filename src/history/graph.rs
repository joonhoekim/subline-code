//! The lines that connect commits, one row for each commit. Every row is
//! finished as it is read, so a long history can start at once.
use std::collections::HashSet;

/// Lanes that are drawn. More of them are still followed.
const DRAWN: usize = 40;

/// A character and the lane whose colour it has.
pub type Cell = (char, u8);

#[derive(Default)]
pub struct Graph {
    /// The commit each lane leads to.
    lanes: Vec<Option<u64>>,
    /// A clock that was wrong can bring a parent before its child.
    seen: HashSet<u64>,
}

/// The first digits of an ID, which are enough to tell commits apart here.
pub fn key(id: &str) -> u64 {
    u64::from_str_radix(id.get(..16).unwrap_or(id), 16).unwrap_or(0)
}

#[derive(Clone, Copy, Default)]
struct Mark {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
}

impl Mark {
    fn symbol(self) -> char {
        match (self.up, self.down, self.left, self.right) {
            (true, true, false, false) => '│',
            (true, true, true, false) => '┤',
            (true, true, false, true) => '├',
            (true, true, true, true) => '┼',
            (true, false, true, false) => '╯',
            (true, false, false, true) => '╰',
            (true, false, true, true) => '┴',
            (false, true, true, false) => '╮',
            (false, true, false, true) => '╭',
            (false, true, true, true) => '┬',
            (false, false, false, false) => ' ',
            _ => '─',
        }
    }
}

impl Graph {
    pub fn next(&mut self, id: &str, parents: &[&str]) -> Box<[Cell]> {
        let id = key(id);
        self.seen.insert(id);
        let above = self.lanes.clone();
        let here = above.iter().position(|l| *l == Some(id));
        let here = here.unwrap_or_else(|| self.free());
        // Branches that begin at this commit end here.
        let mut linked: Vec<usize> = vec![];
        for (i, lane) in self.lanes.iter_mut().enumerate() {
            if *lane == Some(id) {
                *lane = None;
                if i != here {
                    linked.push(i);
                }
            }
        }
        for (n, parent) in parents.iter().map(|p| key(p)).enumerate() {
            if self.seen.contains(&parent) {
                continue;
            }
            if n == 0 {
                self.lanes[here] = Some(parent);
                continue;
            }
            let known = self.lanes.iter().position(|l| *l == Some(parent));
            let lane = known.unwrap_or_else(|| {
                // The place of a line that ends here would read as one line.
                let taken = |i: &usize| *i == here || above.get(*i).is_some_and(Option::is_some);
                let mut lanes = 0..self.lanes.len();
                let free = lanes.find(|i| self.lanes[*i].is_none() && !taken(i));
                let lane = free.unwrap_or(self.lanes.len());
                if lane == self.lanes.len() {
                    self.lanes.push(None);
                }
                self.lanes[lane] = Some(parent);
                lane
            });
            if lane != here {
                linked.push(lane);
            }
        }
        let cells = self.draw(&above, here, &linked);
        while self.lanes.last() == Some(&None) {
            self.lanes.pop();
        }
        cells
    }

    fn free(&mut self) -> usize {
        let free = self.lanes.iter().position(Option::is_none);
        free.unwrap_or_else(|| {
            self.lanes.push(None);
            self.lanes.len() - 1
        })
    }

    fn draw(&self, above: &[Option<u64>], here: usize, linked: &[usize]) -> Box<[Cell]> {
        let count = self.lanes.len().max(above.len()).min(DRAWN);
        let is_used = |lanes: &[Option<u64>], i: usize| lanes.get(i).is_some_and(Option::is_some);
        let mut marks: Vec<_> = (0..count)
            .map(|i| Mark {
                up: is_used(above, i),
                down: is_used(&self.lanes, i),
                ..Default::default()
            })
            .collect();
        let mut between = vec![None; count];
        for &lane in linked {
            let (from, to) = (lane.min(here), lane.max(here));
            for i in from..=to.min(count.saturating_sub(1)) {
                if i > from {
                    marks[i].left = true;
                }
                if i < to {
                    marks[i].right = true;
                    between[i] = Some(lane);
                }
            }
        }
        let mut cells = vec![];
        for (i, mark) in marks.into_iter().enumerate() {
            let symbol = if i == here { '●' } else { mark.symbol() };
            cells.push((symbol, i as u8));
            cells.push(match between[i] {
                Some(lane) => ('─', lane.min(DRAWN) as u8),
                None => (' ', 0),
            });
        }
        while cells.last().is_some_and(|c| c.0 == ' ') {
            cells.pop();
        }
        cells.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(commits: &[(&str, &[&str])]) -> Vec<String> {
        // Names stand for IDs, which are hexadecimal.
        let id = |name: &str| format!("{:016x}", name.bytes().next().unwrap());
        let mut graph = Graph::default();
        let rows = commits.iter().map(|(name, parents)| {
            let parents: Vec<_> = parents.iter().map(|p| id(p)).collect();
            let parents: Vec<_> = parents.iter().map(String::as_str).collect();
            graph
                .next(&id(name), &parents)
                .iter()
                .map(|c| c.0)
                .collect()
        });
        rows.collect()
    }

    #[test]
    fn a_merge_opens_a_lane_that_ends_where_the_branch_began() {
        let rows = draw(&[
            ("m", &["b", "x"]),
            ("x", &["y"]),
            ("b", &["a"]),
            ("y", &["a"]),
            ("a", &["r"]),
            ("r", &[]),
        ]);
        assert_eq!(rows, ["●─╮", "│ ●", "● │", "│ ●", "●─╯", "●"]);
    }

    #[test]
    fn tips_get_lanes_of_their_own_and_connections_cross_others() {
        let rows = draw(&[
            ("p", &["a"]),
            ("q", &["b"]),
            ("s", &["a"]),
            ("m", &["b", "a"]),
            ("a", &["b"]),
            ("b", &[]),
        ]);
        assert_eq!(rows, ["●", "│ ●", "│ │ ●", "├─┼─┼─●", "●─┼─╯ │", "●─┴───╯"]);
    }

    #[test]
    fn a_parent_that_came_before_its_child_leaves_no_open_line() {
        let rows = draw(&[("a", &[]), ("c", &["a"]), ("d", &["e"]), ("e", &[])]);
        assert_eq!(rows, ["●", "●", "●", "●"]);
        let mut graph = Graph::default();
        for i in 0..100 {
            let row = graph.next(&format!("{i:016x}"), &[&format!("{:016x}", i + 1000)]);
            assert!(row.len() <= 2 * DRAWN);
        }
    }
}
