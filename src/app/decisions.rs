//! Open the card of something that waits for the user.
use super::*;
use crate::decisions::{Item, card::Card};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecisionAction {
    /// The first one, those of the selected worktree before the rest.
    First,
    /// The first one of a worktree.
    At(usize),
    /// One of the selected worktree, by its position in the overview.
    Row(usize),
}

pub const SHOW: Command = Command {
    id: "decisions.show",
    name: "Questions and permissions",
    place: Place::Window,
    bindings: &[char('W')],
    help: HelpRow::Row(&["decisions.show"], "Questions and permissions for you"),
    action: |app| {
        let waits = app.board.count() > 0;
        waits.then_some(Action::Decisions(DecisionAction::First))
    },
    available: |app| app.board.count() > 0,
};

impl DecisionAction {
    pub fn run(self, app: &mut App) {
        let item: Option<Item> = match self {
            Self::First => {
                let here = app.waiting_at(app.selected).into_iter().next();
                here.or_else(|| app.board.items().into_iter().next())
            }
            Self::At(tree) => app.waiting_at(tree).into_iter().next(),
            Self::Row(i) => app.waiting_at(app.selected).into_iter().nth(i),
        };
        if let Some(item) = item {
            app.overlay.open(Card::new(item));
        }
    }
}

#[cfg(test)]
mod tests;
