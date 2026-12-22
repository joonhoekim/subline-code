//! Workspace groups live agents by their lead, independently of tab ownership.
//! The modules below start agents and continue their conversations.
pub mod catalog;
pub mod handoff;
pub mod launcher;
pub mod options;
pub mod resume;

use crate::{
    sessions::{Session, Worker},
    workspace::Worktree,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
pub enum Member<'a> {
    Session(&'a Session),
    Worker(&'a Worker),
}

impl Member<'_> {
    fn id(self) -> u64 {
        match self {
            Self::Session(s) => s.id,
            Self::Worker(w) => w.id,
        }
    }
}

pub struct Team<'a> {
    pub lead: &'a Session,
    pub members: Vec<(usize, Member<'a>)>,
}

pub fn teams<'a>(trees: &'a [Worktree], workers: &'a [Worker]) -> Vec<Vec<Team<'a>>> {
    let sessions = || {
        trees
            .iter()
            .enumerate()
            .flat_map(|(owner, tree)| tree.sessions.iter().map(move |s| (owner, s)))
    };
    let parents: HashMap<_, _> = sessions().map(|(_, s)| (s.id, s.parent)).collect();
    let mut agents: HashSet<_> = sessions()
        .filter(|(_, s)| s.agent_program.is_some())
        .map(|(_, s)| s.id)
        .collect();
    // An unrecognised launcher can still be the parent of a delegated run.
    agents.extend(workers.iter().map(|w| w.parent));
    let mut children = HashMap::<_, Vec<Member>>::new();
    let mut leads = Vec::new();
    for (owner, session) in sessions().filter(|(_, s)| agents.contains(&s.id)) {
        // Skip intervening shells. Stop at the edge of the visible workspace.
        let mut parent = session.parent;
        for _ in 0..parents.len() {
            let Some(id) = parent else { break };
            if agents.contains(&id) {
                break;
            }
            parent = parents.get(&id).copied().flatten();
        }
        if let Some(id) = parent.filter(|id| parents.contains_key(id) && agents.contains(id)) {
            children
                .entry(id)
                .or_default()
                .push(Member::Session(session));
        } else {
            leads.push((owner, session));
        }
    }
    for worker in workers {
        children
            .entry(worker.parent)
            .or_default()
            .push(Member::Worker(worker));
    }

    let mut groups: Vec<Vec<Team>> = (0..trees.len()).map(|_| Vec::new()).collect();
    for (owner, lead) in leads {
        let mut members = Vec::new();
        let mut stack = vec![(0, Member::Session(lead))];
        while let Some((depth, member)) = stack.pop() {
            if depth > 0 {
                members.push((depth, member));
            }
            if let Some(group) = children.remove(&member.id()) {
                stack.extend(group.into_iter().rev().map(|child| (depth + 1, child)));
            }
        }
        groups[owner].push(Team { lead, members });
    }
    groups
}
