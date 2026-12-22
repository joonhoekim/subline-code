//! Find files in the list of changes by name. Actions on a heading or folder
//! then apply to the files that are shown.
use super::Change;
use crate::widgets::TextField;

#[derive(Default)]
pub struct Filter {
    pub text: TextField,
    pub open: bool,
    /// The field has the keyboard, and not the list.
    pub typing: bool,
}

/// Every word has to be somewhere in the path, or in the name before a rename.
pub struct Words(Vec<String>);

impl Filter {
    pub fn words(&self) -> Words {
        let text = if self.open { &*self.text } else { "" };
        Words(text.split_whitespace().map(str::to_lowercase).collect())
    }
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn has(&self, change: &Change) -> bool {
        let names = [Some(&change.key.path), change.from.as_ref()];
        self.is_empty()
            || names.into_iter().flatten().any(|path| {
                let path = path.to_string_lossy().to_lowercase();
                self.0.iter().all(|word| path.contains(word))
            })
    }
}
