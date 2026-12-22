//! Each leaf names the visible tab of one pane in the worktree.
//! Geometry and the terminal backend are deliberately outside this module.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Dock {
    Tab(usize),
    Split {
        horizontal: bool,
        ratio: u16,
        children: Box<[Dock; 2]>,
    },
}

impl Dock {
    pub fn first(&self) -> usize {
        match self {
            Self::Tab(n) => *n,
            Self::Split { children, .. } => children[0].first(),
        }
    }
    pub fn visible(&self, order: &mut Vec<usize>) {
        match self {
            Self::Tab(n) => order.push(*n),
            Self::Split { children, .. } => {
                for child in children.iter() {
                    child.visible(order);
                }
            }
        }
    }

    pub fn contains(&self, tab: usize) -> bool {
        match self {
            Self::Tab(n) => *n == tab,
            Self::Split { children, .. } => children.iter().any(|c| c.contains(tab)),
        }
    }
    pub fn map(&mut self, f: impl Fn(usize) -> usize + Copy) {
        match self {
            Self::Tab(n) => *n = f(*n),
            Self::Split { children, .. } => {
                for child in children.iter_mut() {
                    child.map(f)
                }
            }
        }
    }
    pub fn remove(self, tab: usize) -> Option<Self> {
        self.filter_map(&mut |n| (n != tab).then_some(n))
    }
    pub fn filter_map(self, f: &mut impl FnMut(usize) -> Option<usize>) -> Option<Self> {
        match self {
            Self::Tab(n) => f(n).map(Self::Tab),
            Self::Split {
                horizontal,
                ratio,
                children,
            } => {
                let [a, b] = *children;
                match (a.filter_map(f), b.filter_map(f)) {
                    (Some(a), Some(b)) => Some(Self::Split {
                        horizontal,
                        ratio,
                        children: Box::new([a, b]),
                    }),
                    (a, b) => a.or(b),
                }
            }
        }
    }
    pub fn insert(&mut self, target: usize, tab: usize, edge: Edge) {
        match self {
            Self::Tab(n) if *n == target => {
                let mut pair = [Self::Tab(target), Self::Tab(tab)];
                if matches!(edge, Edge::Top | Edge::Left) {
                    pair.swap(0, 1)
                }
                *self = Self::Split {
                    horizontal: edge.horizontal(),
                    ratio: 500,
                    children: Box::new(pair),
                };
            }
            Self::Split { children, .. } => {
                for child in children.iter_mut() {
                    child.insert(target, tab, edge);
                }
            }
            _ => (),
        }
    }
    pub fn resize(&mut self, path: &[usize], value: u16) {
        if let Self::Split {
            children, ratio, ..
        } = self
        {
            if let Some((&i, tail)) = path.split_first() {
                children[i].resize(tail, value);
            } else {
                *ratio = value.min(1000);
            }
        }
    }
}
