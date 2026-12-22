//! Follows shell text to tell where a quoted word stays one word. Inside
//! other quotes or a here-document the shell would still run a `$(...)`.

#[derive(Default)]
pub struct Quoting {
    quote: Option<char>,
    escaped: bool,
    comment: bool,
    document: bool,
    last: Option<char>,
    /// An odd number of backslashes stands before this place in '...'.
    slash: bool,
}

impl Quoting {
    pub fn read(&mut self, text: &str) {
        for c in text.chars() {
            let last = self.last.replace(c);
            if self.comment {
                self.comment = c != '\n';
            } else if self.escaped {
                self.escaped = false;
            } else if c == '\\' && self.quote != Some('\'') {
                self.escaped = true;
            } else if let Some(quote) = self.quote {
                let slash = self.slash;
                self.slash = c == '\\' && !slash;
                if c == quote || c == '\'' && quote == '$' {
                    // fish does not end the quote here, the others do.
                    self.document |= quote == '\'' && slash;
                    self.slash = false;
                    self.quote = None;
                }
            } else if c == '\'' && last == Some('$') {
                // $'...' has escapes, unlike '...'.
                self.quote = Some('$');
            } else if matches!(c, '\'' | '"' | '`') {
                self.quote = Some(c);
            } else if c == '#' {
                self.comment = last.is_none_or(|l| l.is_whitespace() || ";&|()".contains(l));
            } else if c == '<' && last == Some('<') {
                self.document = true;
            }
        }
    }

    /// A quoted word was added.
    pub fn word(&mut self) {
        self.last = Some('\'');
    }

    pub fn plain(&self) -> bool {
        self.quote.is_none() && !self.escaped && !self.comment && !self.document
    }
}
