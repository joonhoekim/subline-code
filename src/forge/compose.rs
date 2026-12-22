//! Write a comment, a reply or a new pull request. The dialog names where the
//! text goes, and what stands in it is what is sent. Leaving keeps the text.
use super::{
    drafts::{self, Text},
    propose::{self, Hurdle, Proposal},
    requests::Place,
};
use crate::{
    Action, App,
    app::{BranchAction, RequestAction},
    instructions::draft::{self, Drafting, Run},
    keys,
    overlay::{Flow, Overlay},
    sessions::{clean, reorders},
    theme, tree,
    ui::{self, ClearOverlay, Layout, cut, inset, row, strip},
    widgets::{Ask, TextField},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    widgets::Block,
};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};
use std::{
    mem,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};
use subline_forge::{Act, Client, Programs, Subject, act::Draft};
use unicode_width::UnicodeWidthStr;

pub enum What {
    Comment,
    Reply { thread: String },
    Create(Box<Proposal>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Title,
    Base,
    Draft,
    Body,
}

/// The title and the description exactly as they stand there.
pub type Written = (String, String);

pub struct Composer {
    what: What,
    place: Place,
    client: Client,
    subject: Subject,
    heading: String,
    notes: Vec<String>,
    /// The name of the kept text.
    name: String,
    /// The text without a word of the user. It is not worth keeping, and a
    /// newer one can say more.
    blank: Text,
    title: TextField,
    base: TextField,
    draft: bool,
    body: TextArea<'static>,
    focus: Field,
    error: Option<String>,
    drafting: Drafting,
    /// The branch to merge into when the draft began.
    against: String,
    /// Title and description before a draft took their place, and that draft.
    replaced: Option<(Written, Written)>,
}

impl Composer {
    /// `context` is what a reply answers.
    pub fn new(
        app: &App,
        what: What,
        place: Place,
        (client, subject): (Client, Subject),
        heading: String,
        context: Vec<String>,
    ) -> Self {
        let name = match &what {
            What::Comment => "comment".into(),
            What::Reply { thread } => format!("reply {thread}"),
            // The worktree can be on another branch by the next time.
            What::Create(proposal) => format!("create {}:{}", proposal.source, proposal.branch),
        };
        let name = drafts::name(&place, &name);
        let blank = match &what {
            What::Create(proposal) => Text {
                title: clean(&proposal.title).trim().to_owned(),
                base: proposal.base.clone(),
                draft: false,
                body: proposal.body.clone(),
            },
            _ => Text::default(),
        };
        let kept = app.forge.requests.drafts.get(&name);
        let sent = kept.as_ref().is_some_and(|d| d.sent);
        let text = kept.map_or_else(|| blank.clone(), |d| d.text);
        let mut body = TextArea::from(text.body.lines());
        if !matches!(what, What::Create(_)) {
            body.move_cursor(CursorMove::Bottom);
            body.move_cursor(CursorMove::End);
        }
        body.set_wrap_mode(WrapMode::WordOrGlyph);
        body.set_cursor_line_style(Style::default());
        body.set_placeholder_text("Markdown");
        let creates = matches!(what, What::Create(_));
        Self {
            place,
            client,
            subject,
            heading,
            notes: context,
            name,
            blank,
            title: clean(&text.title).as_str().into(),
            base: clean(&text.base).as_str().into(),
            draft: text.draft,
            body,
            focus: if creates { Field::Title } else { Field::Body },
            error: sent.then(|| "This was sent, but no answer came. Look for it first".into()),
            what,
            drafting: Drafting::Off,
            against: String::new(),
            replaced: None,
        }
    }

    fn creates(&self) -> bool {
        matches!(self.what, What::Create(_))
    }

    fn text(&self) -> Text {
        Text {
            title: self.title.trim().to_owned(),
            base: self.base.trim().to_owned(),
            draft: self.draft,
            body: self.body.lines().join("\n").trim_end().to_owned(),
        }
    }

    /// Title and description, as a draft has them.
    fn both(&self) -> String {
        let text = self.text();
        format!("{}\n\n{}", text.title, text.body)
    }

    fn show(&mut self, title: &str, body: &str) {
        self.title = clean(title).as_str().into();
        let mut area = TextArea::from(body.split('\n'));
        area.set_wrap_mode(WrapMode::WordOrGlyph);
        area.set_cursor_line_style(Style::default());
        area.set_placeholder_text("Markdown");
        self.body = area;
    }

    pub fn written(&self) -> Written {
        (self.title.to_string(), self.body.lines().join("\n"))
    }

    fn place(&mut self, draft: &str) {
        let before = self.written();
        let (title, body) = draft::title_and_body(draft);
        self.show(&title, &body);
        self.replaced = Some((before, self.written()));
    }

    /// The text the user had, while the draft stands there unchanged.
    fn before(&self) -> Option<&Written> {
        let (before, draft) = self.replaced.as_ref()?;
        (*draft == self.written()).then_some(before)
    }

    /// Start a draft, agree to one, stop it, use it or take it back.
    pub fn draft(&mut self, app: &App) {
        let (What::Create(proposal), Place::New(root)) = (&self.what, &self.place) else {
            return;
        };
        self.error = None;
        if self.drafting.runs() {
            self.drafting = Drafting::Off;
            return;
        }
        if let Some(before) = self.before().cloned() {
            self.show(&before.0, &before.1);
            (self.replaced, self.drafting) = (None, Drafting::Off);
            return;
        }
        if let Some(text) = self.drafting.take() {
            return self.place(&text);
        }
        let trees = app.trees.iter();
        let mut project = trees
            .filter(|w| w.tree.root == *root)
            .map(|w| &w.tree.project);
        let project = project.next().unwrap_or(root).clone();
        let written = self.both();
        self.against = self.base.trim().to_owned();
        let repo = &proposal.client.repo;
        let run = Run::start(draft::Order {
            root: root.clone(),
            project,
            stores: app.stores.clone(),
            agents: app.hands.agents.clone(),
            agreed: self.drafting.agreed(),
            what: draft::What::Pull {
                host: repo.host.clone(),
                path: repo.path.clone(),
                base: self.against.clone(),
                written: written.clone(),
            },
        });
        self.drafting = Drafting::Runs(run, written);
    }

    /// Keep the text for the next time. One that was sent before stays marked
    /// until somebody changes it.
    fn keep(&self, app: &mut App) -> Result<(), String> {
        let text = self.text();
        let drafts = &mut app.forge.requests.drafts;
        let kept = drafts.get(&self.name);
        if kept.as_ref().is_some_and(|d| d.text == text) {
            return Ok(());
        }
        if text == self.blank {
            // Most dialogs are left without a word.
            return kept.map_or(Ok(()), |_| drafts.forget(&self.name));
        }
        drafts.keep(&self.name, text, false)
    }

    fn act(&self) -> Result<Act, String> {
        let text = self.text();
        if let What::Create(proposal) = &self.what {
            if text.title.is_empty() {
                return Err("Enter a title".into());
            }
            if text.base.is_empty() {
                return Err("Enter the branch to merge into".into());
            }
            return Ok(Act::Create(Draft {
                title: text.title,
                body: text.body,
                base: text.base,
                branch: proposal.branch.clone(),
                source: proposal.source.clone(),
                draft: text.draft,
            }));
        }
        if text.body.is_empty() {
            return Err("Write something first".into());
        }
        Ok(match &self.what {
            What::Reply { thread } => Act::Reply {
                thread: thread.clone(),
                body: text.body,
            },
            _ => Act::Comment { body: text.body },
        })
    }

    /// Hand the dialog to a question that can bring it back.
    fn take(&mut self) -> Self {
        Self {
            what: mem::replace(&mut self.what, What::Comment),
            place: self.place.clone(),
            client: self.client.clone(),
            subject: mem::take(&mut self.subject),
            heading: mem::take(&mut self.heading),
            notes: mem::take(&mut self.notes),
            name: mem::take(&mut self.name),
            blank: mem::take(&mut self.blank),
            title: mem::take(&mut self.title),
            base: mem::take(&mut self.base),
            draft: self.draft,
            body: mem::take(&mut self.body),
            focus: self.focus,
            error: None,
            drafting: mem::take(&mut self.drafting),
            against: mem::take(&mut self.against),
            replaced: self.replaced.take(),
        }
    }

    /// Lines that act on GitLab are named first, as the text alone does not
    /// say what they do.
    fn send(&mut self, app: &mut App) -> Flow {
        let kind = self.client.repo.kind;
        let actions = self.act().map(|act| act.quick_actions(kind));
        let Some(actions) = actions.ok().filter(|a| !a.is_empty()) else {
            return self.deliver(app);
        };
        // The question may be the last thing this window shows.
        app.error = self.keep(app).err();
        let mut form = self.take();
        Flow::then(move |app| {
            let title = "Let these lines act on GitLab?";
            let note = "They are carried out, not shown as text.";
            let lines = actions.iter().map(|line| clean(line)).collect();
            let choices = vec![('s', "Send")];
            app.overlay
                .open(Ask::new(title, note, lines, choices, move |app, choice| {
                    if choice.is_none() || matches!(form.deliver(app), Flow::Stay) {
                        app.overlay.open(form);
                    }
                    Ok(true)
                }));
            Ok(true)
        })
    }

    fn deliver(&mut self, app: &mut App) -> Flow {
        let sent = self.act().and_then(|act| {
            let requests = &mut app.forge.requests;
            requests.free(&self.place)?;
            // It is forgotten once the service has it. A text that cannot be
            // saved can still go out.
            let kept = requests.drafts.keep(&self.name, self.text(), true);
            app.error = kept.err();
            app.send_change(
                self.place.clone(),
                self.client.clone(),
                self.subject.clone(),
                act,
                Some(self.name.clone()),
            )
        });
        match sent {
            Ok(()) => Flow::Close,
            Err(error) => {
                self.error = Some(error);
                Flow::Stay
            }
        }
    }

    fn drafts(&self, app: &App) -> bool {
        self.creates() && app.hands.drafts()
    }

    fn turn(&mut self, delta: usize) {
        let all = [Field::Title, Field::Base, Field::Draft, Field::Body];
        if self.creates() {
            let at = all.iter().position(|f| *f == self.focus).unwrap_or(0);
            self.focus = all[(at + delta) % all.len()];
        }
    }

    fn key(&mut self, app: &mut App, key: crossterm::event::KeyEvent) -> Flow {
        self.error = None;
        match (key.code, self.focus) {
            (Key::Esc, _) => {
                app.error = self.keep(app).err();
                return Flow::Close;
            }
            _ if keys::compose::SEND.pressed(&key) => return self.send(app),
            _ if keys::compose::DRAFT.pressed(&key) && self.drafts(app) => self.draft(app),
            (Key::Tab, _) => self.turn(1),
            (Key::BackTab, _) => self.turn(3),
            (Key::Enter, Field::Title | Field::Base) => self.turn(1),
            (Key::Enter | Key::Char(' '), Field::Draft) => self.draft = !self.draft,
            (_, Field::Draft) => {}
            (_, Field::Title) => {
                let _ = self.title.key(&key);
            }
            (_, Field::Base) => {
                let _ = self.base.key(&key);
            }
            (Key::Enter, Field::Body) => self.body.insert_newline(),
            // The widget would type the character itself.
            (Key::Char(c), Field::Body) if c.is_control() => {}
            (_, Field::Body) => {
                self.body.input(key);
            }
        }
        Flow::Stay
    }

    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let line = || clean(&text.trim().replace(['\n', '\t'], " "));
        match self.focus {
            Field::Title => {
                let _ = self.title.insert(&line());
            }
            Field::Base => {
                let _ = self.base.insert(&line());
            }
            Field::Draft => {}
            Field::Body => {
                // What stands here is what is sent, in the order it is read.
                let allowed = |c: &char| match c {
                    '\n' | '\t' => true,
                    c => !c.is_control() && !reorders(*c),
                };
                let text: String = text.chars().filter(allowed).collect();
                self.body.insert_str(text);
            }
        }
    }
}

/// The only choice of the dialog.
const DRAFT: Action = Action::Choice(0);
const FIELD: fn(Field) -> Action = |f| Action::Request(RequestAction::Field(f));

impl Overlay for Composer {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let (width, height) = (a.width.min(90), a.height.min(24));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        let border = Block::bordered().border_style(Style::new().fg(p.mint));
        f.render_widget(border.bg(p.side), outer);
        let area = inset(outer, 2, 1);
        let heading = tree::fit(&self.heading, area.width);
        row(f, area, 0, heading.fg(p.mint).bold());
        let mut used = 1;
        if let What::Create(proposal) = &self.what {
            let line = strip(area, used);
            row(f, line, 0, "Title ".fg(p.muted));
            let field = cut(line, 6, line.width);
            f.buffer_mut().set_style(field, Style::new().bg(p.selected));
            layout.add(field, FIELD(Field::Title));
            self.title
                .draw(f, field, self.focus == Field::Title, p.text);
            let line = strip(area, used + 1);
            row(f, line, 0, "Into  ".fg(p.muted));
            let wide = (line.width / 2).saturating_sub(6).max(8);
            let field = cut(line, 6, wide);
            f.buffer_mut().set_style(field, Style::new().bg(p.selected));
            layout.add(field, FIELD(Field::Base));
            self.base.draw(f, field, self.focus == Field::Base, p.text);
            let label = if self.draft { "[x] Draft" } else { "[ ] Draft" };
            let toggle = cut(line, 6 + wide + 1, 11);
            let on = self.focus == Field::Draft;
            layout.button(f, toggle, label, on, FIELD(Field::Draft));
            let from = format!("from {}:{}", proposal.source, proposal.branch);
            let rest = cut(line, 6 + wide + 13, line.width);
            row(f, rest, 0, tree::fit(&from, rest.width).fg(p.muted));
            used += 2;
        }
        // The text keeps at least two rows, also in the smallest window.
        let room = area.height.saturating_sub(used + 4);
        let ink = if self.creates() { p.gold } else { p.muted };
        for note in self.notes.iter().take(usize::from(room.min(6))) {
            row(f, area, used, tree::fit(note, area.width).fg(ink));
            used += 1;
        }
        let body = Rect::new(
            area.x,
            area.y + used,
            area.width,
            (area.height - 2).saturating_sub(used).max(1),
        );
        f.buffer_mut()
            .set_style(body, Style::new().bg(p.base).fg(p.text));
        layout.add(body, FIELD(Field::Body));
        f.render_widget(&self.body, body);
        if self.focus == Field::Body {
            // An input method shows its text at the terminal's own cursor.
            let cursor = self.body.screen_cursor();
            let (top, left) = self.body.scroll_offset();
            let x = (cursor.col as u16).saturating_sub(left);
            let y = (cursor.row as u16).saturating_sub(top);
            f.set_cursor_position((
                body.x + x.min(body.width - 1),
                body.y + y.min(body.height - 1),
            ));
        }
        let notice = strip(area, area.height - 2);
        let says = self.drafting.says();
        if let Some((text, good)) = says.as_ref().filter(|_| self.error.is_none()) {
            let ink = match good {
                Some(true) => p.mint,
                Some(false) => p.red,
                None => p.gold,
            };
            let lines = ui::wrap(text, usize::from(area.width).max(1));
            // It covers the end of the text only as far as it needs to. The
            // question whom to give the code has to be there in full.
            let room = match self.drafting {
                Drafting::Told { .. } => area.height - 2,
                _ => body.height + 1,
            };
            let count = (lines.len() as u16).min(room);
            let place = Rect {
                y: notice.bottom() - count,
                height: count,
                ..notice
            };
            f.render_widget(ClearOverlay, place);
            ui::paint(f, place, p.side);
            for (line, text) in place.rows().zip(lines) {
                row(f, line, 0, text.fg(ink));
            }
        }
        match &self.error {
            Some(error) => row(f, notice, 0, clean(error).fg(p.red)),
            None if says.is_some() => {}
            None => row(f, notice, 0, "Esc keeps the text for later".fg(p.muted)),
        }
        let bar = strip(area, area.height - 1);
        layout.shortcut(f, cut(bar, 0, 11), "Esc", "Back", false, Action::Cancel);
        let label = if self.creates() { "Create" } else { "Send" };
        let hint = keys::compose::SEND.key();
        let size = (label.width() + hint.width()) as u16 + 4;
        let send = cut(bar, bar.width.saturating_sub(size), size);
        layout.shortcut(f, send, &hint, label, true, Action::Submit);
        if self.drafts(app) {
            let title = match self.before() {
                Some(_) => "Undo draft",
                None => self.drafting.button(),
            };
            let hint = keys::compose::DRAFT.key();
            let hint = if bar.width >= 60 { hint.as_str() } else { "" };
            let size = (title.width() + hint.width()) as u16 + 4;
            layout.shortcut(f, cut(bar, 12, size), hint, title, false, DRAFT);
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        match event {
            Event::Key(key) => return Ok(self.key(app, key)),
            Event::Paste(text) => self.paste(&text),
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Cancel) => {
                            app.error = self.keep(app).err();
                            return Ok(Flow::Close);
                        }
                        Some(Action::Submit) => return Ok(self.send(app)),
                        Some(DRAFT) => self.draft(app),
                        Some(Action::Request(RequestAction::Field(field))) => {
                            self.focus = field;
                            self.draft ^= field == Field::Draft;
                        }
                        _ => {}
                    }
                }
                MouseEventKind::ScrollUp => self.body.scroll((-2, 0)),
                MouseEventKind::ScrollDown => self.body.scroll((2, 0)),
                _ => {}
            },
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if !self.drafting.runs() {
            return None;
        }
        if self.base.trim() != self.against {
            let text = "The branch to merge into is another one now. Draft again";
            self.drafting = Drafting::Failed(text.into());
            return Some(Flow::Stay);
        }
        let now = self.both();
        if let Some(text) = self.drafting.poll(&now)? {
            self.place(&text);
        }
        Some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.drafting.runs()
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

/// Reads the branch while the window goes on, then opens the dialog.
pub struct Preparing {
    root: PathBuf,
    job: mpsc::Receiver<Result<Proposal, Hurdle>>,
    failed: Option<Hurdle>,
    /// Begin with a draft.
    draft: bool,
}

impl Preparing {
    pub fn new(root: &Path, programs: Programs, draft: bool) -> Self {
        let (send, job) = mpsc::channel();
        let from = root.to_owned();
        thread::spawn(move || {
            let _ = send.send(propose::propose(&from, None, &programs));
        });
        Self {
            root: root.to_owned(),
            job,
            failed: None,
            draft,
        }
    }
}

impl Overlay for Preparing {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let error = self.failed.as_ref().map(|h| match h {
            Hurdle::Push(text) => format!("{text}. Enter opens the branch tab, where you can push"),
            Hurdle::Other(text) => text.clone(),
        });
        let note = "Reading the branch…";
        ui::prompt::notice(f, layout, "New pull request", note, error.as_deref());
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let push = matches!(self.failed, Some(Hurdle::Push(_)));
        Ok(match event {
            Event::Key(k) => match k.code {
                Key::Esc => Flow::Close,
                Key::Char('c') if k.modifiers.contains(Mod::CONTROL) => Flow::Close,
                Key::Enter if push => {
                    Flow::then(|app| app.act(Action::Branch(BranchAction::Open(None))))
                }
                Key::Enter if self.failed.is_some() => Flow::Close,
                _ => Flow::Stay,
            },
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    Some(Action::Cancel) => Flow::Close,
                    _ => Flow::Stay,
                }
            }
            _ => Flow::Stay,
        })
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        if self.failed.is_some() {
            return None;
        }
        let answer = match self.job.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(Hurdle::Other("Reading stopped. Try again".into())),
            Ok(answer) => answer,
        };
        match answer {
            Ok(proposal) => {
                let place = Place::New(self.root.clone());
                let draft = self.draft;
                Some(Flow::then(move |app| {
                    let repo = &proposal.client.repo;
                    let word = repo.kind.pull();
                    let heading = format!("New {word} in {} on {}", repo.path, repo.host);
                    let client = proposal.client.clone();
                    let subject = Subject::default();
                    let notes = proposal.notes.clone();
                    let what = What::Create(Box::new(proposal));
                    let mut form =
                        Composer::new(app, what, place, (client, subject), heading, notes);
                    if draft {
                        form.draft(app);
                    }
                    app.overlay.open(form);
                    Ok(true)
                }))
            }
            Err(hurdle) => {
                self.failed = Some(hurdle);
                Some(Flow::Stay)
            }
        }
    }

    fn waits(&self) -> bool {
        self.failed.is_none()
    }

    fn holds_projects(&self) -> bool {
        true
    }
}
