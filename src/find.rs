//! Find in the page on screen. A page takes part by lending its text and
//! showing a position in it. The search itself runs on a thread.
use crate::keys;
use crate::{
    App, Page,
    background::{Job, Pace},
    files::Preview,
    theme,
    ui::{Layout, cut, paint, row},
    widgets::{Edit, TextField},
};
use crossterm::event::{Event, KeyCode as Key, KeyEvent, KeyModifiers};
use ratatui::{Frame, layout::Rect, style::Stylize};
use std::{path::PathBuf, sync::Arc, time::Duration};

const QUERY: usize = 1024;
/// Enough to mark and count. More matches show as this many and a plus.
pub const LIMIT: usize = 10_000;

/// A match, in bytes of a line of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// What a page lends to the search. Lines are the text as it is shown, without
/// control characters and before it is wrapped.
pub trait Text {
    fn lines(&self) -> Arc<Vec<String>>;

    /// A number that is different for every text, also of the same page.
    fn version(&self) -> u64;

    /// Bring in what is not loaded yet. The version changes when it arrives.
    fn load_all(&self);

    /// More of the text is on its way.
    fn loading(&self) -> bool;

    /// How much of a longer text there is, once everything wanted is loaded.
    fn limit(&self) -> Option<String>;

    /// The first line on screen, where the search begins.
    fn top(&self) -> usize;

    fn reveal(&self, hit: Hit);
}

/// The matches a page marks while it draws.
#[derive(Clone, Copy, Default)]
pub struct Marks<'a> {
    pub hits: &'a [Hit],
    pub current: Option<Hit>,
}

impl Marks<'_> {
    pub fn line(&self, line: usize) -> &[Hit] {
        let from = self.hits.partition_point(|h| h.line < line);
        let to = self.hits.partition_point(|h| h.line <= line);
        &self.hits[from..to]
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Question {
    text: String,
    case: bool,
    version: u64,
}

#[derive(Default)]
struct Answer {
    question: Option<Question>,
    hits: Vec<Hit>,
    more: bool,
}

/// The bar below one page. There is one search at a time, and it waits when
/// another tab is shown.
pub struct Find {
    root: PathBuf,
    page: Page,
    query: TextField,
    case: bool,
    typing: bool,
    /// Where the query was begun. A longer query searches from there again.
    from: usize,
    current: Option<usize>,
    answer: Answer,
    /// Steps asked for before the answer came.
    steps: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    /// Open the bar, or type in it again.
    Show(usize),
    Case,
    Step(i32),
    Close,
}

impl Find {
    fn question(&self, version: u64) -> Option<Question> {
        (!self.query.is_empty()).then(|| Question {
            text: self.query.to_string(),
            case: self.case,
            version,
        })
    }

    fn answered(&self, version: u64) -> bool {
        self.answer.question == self.question(version)
    }

    fn marks(&self, version: u64) -> Marks<'_> {
        // Positions in an older text would mark the wrong letters.
        let fits = |q: &Question| q.version == version && !self.query.is_empty();
        if !self.answer.question.as_ref().is_some_and(fits) {
            return Marks::default();
        }
        Marks {
            hits: &self.answer.hits,
            current: self.current.and_then(|i| self.answer.hits.get(i).copied()),
        }
    }

    fn step(&mut self, delta: i32) -> Option<Hit> {
        let count = self.answer.hits.len() as i64;
        if count == 0 {
            return None;
        }
        let at = self.current.map_or(0, |i| i as i64 + i64::from(delta));
        let next = at.rem_euclid(count) as usize;
        self.current = Some(next);
        Some(self.answer.hits[next])
    }

    fn status(&self, text: &dyn Text) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        if !self.answered(text.version()) || text.loading() {
            return "…".into();
        }
        let count = self.answer.hits.len();
        let more = if self.answer.more { "+" } else { "" };
        let limit = text
            .limit()
            .map_or(String::new(), |l| format!(" in first {l}"));
        match self.current {
            Some(i) if count > 0 => format!("{}/{count}{more}{limit}", i + 1),
            _ if count > 0 => format!("{count}{more}{limit}"),
            _ => format!("None{limit}"),
        }
    }
}

/// Matches of one line may not overlap. `fold` gives the comparable form.
pub fn search(lines: &[String], query: &str, case: bool, limit: usize) -> (Vec<Hit>, bool) {
    let needle = if case {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    let mut hits = vec![];
    let mut folded = String::new();
    // For each byte of a folded line that is not ASCII, its byte in the line.
    let mut origin: Vec<u32> = vec![];
    for (line, text) in lines.iter().enumerate() {
        let ascii = text.is_ascii();
        let haystack = if case {
            text
        } else if ascii {
            folded.clear();
            folded.push_str(text);
            folded.make_ascii_lowercase();
            &folded
        } else {
            folded.clear();
            origin.clear();
            for (at, c) in text.char_indices() {
                let before = folded.len();
                folded.extend(c.to_lowercase());
                origin.resize(origin.len() + folded.len() - before, at as u32);
            }
            origin.push(text.len() as u32);
            &folded
        };
        for (start, _) in haystack.match_indices(&needle) {
            if hits.len() == limit {
                return (hits, true);
            }
            let mut end = start + needle.len();
            let mut start = start;
            if !case && !ascii {
                // A letter that folds to several counts as a whole.
                let last = origin[end - 1] as usize;
                start = origin[start] as usize;
                end = last + text[last..].chars().next().map_or(0, char::len_utf8);
            }
            hits.push(Hit { line, start, end });
        }
    }
    (hits, false)
}

/// One search on the thread.
pub struct Request {
    lines: Arc<Vec<String>>,
    question: Question,
}

impl Job for Request {
    type Reply = (Asked, Vec<Hit>, bool);
    const PACE: Pace = Pace::fixed(Duration::ZERO);

    fn visible(app: &App) -> Option<Self> {
        let (find, text) = app.finding()?;
        let question = find.question(text.version())?;
        (find.answer.question.as_ref() != Some(&question)).then(|| Self {
            lines: text.lines(),
            question,
        })
    }

    fn read(self) -> Self::Reply {
        let (hits, more) = search(&self.lines, &self.question.text, self.question.case, LIMIT);
        (Asked(self.question), hits, more)
    }

    fn apply((question, hits, more): Self::Reply, app: &mut App) -> bool {
        app.found(question.0, hits, more)
    }
}

/// Keeps the question private to this file.
pub struct Asked(Question);

impl App {
    /// The open search and the text it is about, when that page is active.
    pub fn finding(&self) -> Option<(&Find, &dyn Text)> {
        let find = self.find.as_ref()?;
        let w = self.trees.get(self.selected)?;
        let index = w.active?;
        if w.tree.root != find.root || w.tabs[index].page != find.page {
            return None;
        }
        Some((find, find.page.text(self, index)?))
    }

    /// The active tab, when its page can be searched.
    pub fn searchable(&self) -> Option<usize> {
        let w = self.trees.get(self.selected)?;
        let index = w.active?;
        w.tabs[index].page.text(self, index).map(|_| index)
    }

    pub fn find_marks(&self, index: usize) -> Marks<'_> {
        self.finding()
            .filter(|_| self.current().active == Some(index))
            .map_or(Marks::default(), |(find, text)| find.marks(text.version()))
    }

    pub fn find_waits(&self) -> bool {
        self.finding()
            .is_some_and(|(find, text)| !find.answered(text.version()) || text.loading())
    }

    fn found(&mut self, question: Question, hits: Vec<Hit>, more: bool) -> bool {
        let Some((find, text)) = self.finding() else {
            return false;
        };
        // The query moved on. The next request answers it.
        if find.question(text.version()).as_ref() != Some(&question) {
            return false;
        }
        // The same query over a text that changed keeps its place.
        let again = (find.answer.question.as_ref())
            .is_some_and(|q| (&q.text, q.case) == (&question.text, question.case));
        let old = find.current.and_then(|i| find.answer.hits.get(i));
        let near = |line: usize, start: usize| {
            let at = hits.partition_point(|h| (h.line, h.start) < (line, start));
            if at < hits.len() { at } else { 0 }
        };
        let current = match old {
            Some(old) if again => near(old.line, old.start),
            _ => near(find.from, 0),
        };
        // The first match can also be in the part that has just arrived.
        let reveal = !again || old.is_none() || find.steps != 0;
        let find = self.find.as_mut().expect("the search is open");
        find.current = (!hits.is_empty()).then_some(current);
        find.answer = Answer {
            question: Some(question),
            hits,
            more,
        };
        let steps = std::mem::take(&mut find.steps);
        if reveal && let Some(hit) = find.step(steps) {
            self.reveal_hit(hit);
        }
        true
    }

    fn reveal_hit(&self, hit: Hit) {
        if let Some((_, text)) = self.finding() {
            text.reveal(hit);
        }
    }

    /// The page shows the same text in another form, so positions start over.
    pub fn restart_find(&mut self) {
        let Some((_, text)) = self.finding() else {
            return;
        };
        let from = text.top();
        if let Some(find) = &mut self.find {
            find.from = from;
            find.answer = Answer::default();
            find.current = None;
        }
    }

    pub fn run_find(&mut self, control: Control) -> Result<(), String> {
        match control {
            Control::Show(index) => {
                if self.current().active != Some(index) {
                    self.act(crate::Action::Tabs(crate::app::TabAction::Select(index)))?;
                }
                self.focus_right = false;
                let w = self.current();
                let page = w.tabs[index].page.clone();
                if let Some(file) = self.file_preview(index)
                    && !file.shows_text()
                {
                    if file.picture().is_some() {
                        return Ok(());
                    }
                    // A table is searched as the text it is made of.
                    self.adjust_file(index, Preview::toggle_reading);
                }
                let w = self.current();
                let Some(text) = page.text(self, index) else {
                    return Ok(());
                };
                text.load_all();
                let from = text.top();
                let root = w.tree.root.clone();
                if let Some(find) = &mut self.find
                    && find.page == page
                    && find.root == root
                {
                    find.typing = true;
                    return Ok(());
                }
                // Another file is often searched for the same words.
                let old = self.find.take();
                let case = old.as_ref().is_some_and(|f| f.case);
                self.find = Some(Find {
                    root,
                    page,
                    query: old.map(|f| f.query).unwrap_or_default(),
                    case,
                    typing: true,
                    from,
                    current: None,
                    answer: Answer::default(),
                    steps: 0,
                });
            }
            Control::Close => self.find = None,
            Control::Case => {
                if let Some(find) = &mut self.find {
                    find.case = !find.case;
                }
            }
            Control::Step(delta) => {
                let Some((find, text)) = self.finding() else {
                    return Ok(());
                };
                let ready = find.answered(text.version());
                let find = self.find.as_mut().expect("the search is open");
                if !ready {
                    find.steps += delta;
                } else if let Some(hit) = find.step(delta) {
                    find.from = hit.line;
                    self.reveal_hit(hit);
                }
            }
        }
        Ok(())
    }

    /// Keys for the bar. None leaves the event to the window.
    pub fn find_input(&mut self, event: &Event) -> Option<Result<bool, String>> {
        let typing = self.finding()?.0.typing;
        if self.focus_right {
            return None;
        }
        if !typing {
            // The bar goes before anything else that Esc would leave.
            let esc = matches!(event, Event::Key(k) if k.code == Key::Esc);
            return esc.then(|| self.run_find(Control::Close).map(|_| true));
        }
        let find = self.find.as_mut()?;
        let done = |app: &mut Self, control| Some(app.run_find(control).map(|_| true));
        match event {
            Event::Paste(text) => {
                let line = text.lines().find(|l| !l.is_empty()).unwrap_or_default();
                find.query.insert_clipped(line, QUERY);
            }
            Event::Key(KeyEvent {
                code, modifiers, ..
            }) => match code {
                Key::Esc => return done(self, Control::Close),
                Key::Enter if modifiers.contains(KeyModifiers::SHIFT) => {
                    return done(self, Control::Step(-1));
                }
                Key::Enter | Key::Down => return done(self, Control::Step(1)),
                Key::Up => return done(self, Control::Step(-1)),
                _ if matches!(event, Event::Key(k) if keys::find_bar::CASE.pressed(k)) => {
                    return done(self, Control::Case);
                }
                _ if modifiers.contains(KeyModifiers::ALT) => return None,
                _ => {
                    let Event::Key(key) = event else { return None };
                    let old = find.query.clone();
                    match find.query.key(key) {
                        Ok(Edit::Ignored) => return None,
                        Ok(_) if find.query.len() > QUERY => find.query = old,
                        _ => {}
                    }
                }
            },
            _ => return None,
        }
        Some(Ok(true))
    }

    /// A click on the page leaves the marks and gives its keys back.
    pub fn leave_find(&mut self) {
        if let Some(find) = &mut self.find {
            find.typing = false;
        }
    }

    /// Draw the bar in the last row of `area` and return the rest.
    pub fn draw_find(&self, f: &mut Frame, layout: &mut Layout, index: usize, area: Rect) -> Rect {
        let Some((find, text)) = self.finding() else {
            return area;
        };
        if self.current().active != Some(index) || area.height < 2 {
            return area;
        }
        let p = theme::get();
        let bar = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        let action = |control| crate::Action::Files(crate::app::FileAction::Find(control));
        paint(f, bar, p.rule);
        layout.add(bar, action(Control::Show(index)));
        let mut end = bar.width;
        let status = find.status(text);
        let count = status.chars().count() as u16 + 1;
        for (label, width, on, control) in [
            ("×", 3, false, Control::Close),
            ("›", 3, false, Control::Step(1)),
            ("‹", 3, false, Control::Step(-1)),
            ("Aa", 4, find.case, Control::Case),
        ] {
            // Closing comes first when there is no room for all, and the count
            // before the switch, which has a key.
            let rest = if label == "Aa" { count } else { 0 };
            if end < width + rest + 8 {
                break;
            }
            end -= width;
            layout.button(f, cut(bar, end, width), label, on, action(control));
        }
        if end >= count + 7 {
            end -= count;
            let none = status.starts_with("None");
            let ink = if none { p.red } else { p.muted };
            row(f, cut(bar, end, count), 0, status.fg(ink));
        }
        let typing = find.typing && !self.focus_right && !self.overlay.is_open();
        row(f, bar, 0, "⌕".fg(if typing { p.mint } else { p.muted }));
        let field = cut(bar, 2, end.saturating_sub(3));
        find.query.draw(f, field, typing, p.text);
        Rect {
            height: area.height - 1,
            ..area
        }
    }
}

#[cfg(test)]
mod tests;
