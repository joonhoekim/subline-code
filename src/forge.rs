//! Issues and pull requests of the service that hosts a project. The crate
//! `subline_forge` reads them with the user's `gh` and `glab`. Here is what
//! the window and the commands keep about them.
pub mod links;

use std::path::Path;
use subline_forge::{Client, Problem, Programs};

pub fn client(root: &Path) -> Result<Client, Problem> {
    Client::open(root, &Programs::default())
}
