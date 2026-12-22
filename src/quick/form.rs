//! Create or change one of the user's own quick commands.
use super::{
    Quick, Run, change,
    dialog::{Dialog, Place, frame},
    find,
};
use crate::keys::quick_form;
use crate::{
    Action, App,
    app::QuickAction,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme,
    tree::fit,
    ui::{Layout, cut, inset, paint, row, strip},
    widgets::{Refused, TextField},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers as Mod, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
};
use ratatui_textarea::TextArea;
use unicode_width::UnicodeWidthStr;

pub struct Form {
    place: Place,
    /// The command being changed. None makes a new one.
    old: Option<Quick>,
    name: TextField,
    text: TextArea<'static>,
    run: Run,
    here: bool,
    in_text: bool,
    message: Option<String>,
}

impl Form {
    pub fn new(place: Place, old: Option<Quick>) -> Self {
        let quick = old.clone();
        let text = quick.as_ref().map_or("", |q| q.text.as_str());
        let mut text = TextArea::from(text.lines());
        text.move_cursor(ratatui_textarea::CursorMove::Bottom);
        text.move_cursor(ratatui_textarea::CursorMove::End);
        Self {
            place,
            name: quick.as_ref().map_or("", |q| q.name.as_str()).into(),
            text,
            run: quick.as_ref().map(|q| q.run).unwrap_or_default(),
            here: quick.is_some_and(|q| q.project.is_some()),
            in_text: false,
            message: None,
            old,
        }
    }

    fn quick(&self) -> Quick {
        Quick {
            name: self.name.trim().to_owned(),
            text: self.text.lines().join("\n"),
            run: self.run,
            project: self.here.then(|| self.place.project.clone()),
        }
    }

    fn save(&self) -> Result<Flow, String> {
        let quick = self.quick();
        quick.check()?;
        change(|all| {
            if let Some(old) = &self.old {
                let i = find(all, old)?;
                all[i] = quick.clone();
            } else {
                all.push(quick.clone());
            }
            Ok(())
        })?;
        Ok(self.back(Some(quick)))
    }

    fn back(&self, wanted: Option<Quick>) -> Flow {
        let place = self.place.clone();
        Flow::then(move |app| {
            app.overlay.open(Dialog::open(place, wanted));
            Ok(true)
        })
    }

    fn key(&mut self, k: KeyEvent) -> Result<Flow, String> {
        let ctrl = k.modifiers.contains(Mod::CONTROL);
        match k.code {
            Key::Esc => return Ok(self.back(self.old.clone())),
            Key::Char('c') if ctrl => return Ok(self.back(self.old.clone())),
            _ if quick_form::SAVE.pressed(&k) => return self.save(),
            Key::Tab | Key::BackTab => self.in_text = !self.in_text,
            _ if quick_form::RUNS.pressed(&k) => {
                let i = Run::ALL.iter().position(|r| *r == self.run).unwrap_or(0);
                self.run = Run::ALL[(i + 1) % Run::ALL.len()];
            }
            _ if quick_form::HERE.pressed(&k) => self.here = !self.here,
            Key::Enter if self.in_text && k.modifiers.intersects(Mod::SHIFT | Mod::ALT) => {
                self.text.insert_newline();
            }
            Key::Enter => return self.save(),
            _ if self.in_text => {
                self.text.input(Event::Key(k));
            }
            _ => {
                self.name.key(&k).map_err(refused)?;
            }
        }
        Ok(Flow::Stay)
    }

    fn click(&mut self, action: Action) -> Result<Flow, String> {
        match action {
            Action::Cancel => return Ok(self.back(self.old.clone())),
            Action::Submit => return self.save(),
            Action::Quick(QuickAction::Field(text)) => self.in_text = text,
            Action::Quick(QuickAction::Runs(run)) => self.run = run,
            Action::Quick(QuickAction::Here(here)) => self.here = here,
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn paste(&mut self, text: &str) -> Result<Flow, String> {
        if self.in_text {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            self.text.insert_str(text);
        } else {
            self.name.insert(text.trim_end()).map_err(refused)?;
        }
        Ok(Flow::Stay)
    }
}

fn refused(why: Refused) -> String {
    match why {
        Refused::Control => "Use one line without control characters",
        Refused::TooLong => "The name is too long",
    }
    .into()
}

impl Overlay for Form {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        layout.targets.clear();
        let r = frame(f, 72, 17);
        let title = if self.old.is_some() {
            "Edit quick command"
        } else {
            "New quick command"
        };
        row(f, r, 0, title.bold().fg(p.mint));
        let roomy = r.height >= 14;
        let gap = u16::from(roomy);
        let name = |f: &mut Frame, y: u16, title: &str, on: bool| {
            row(
                f,
                r,
                y,
                title.to_owned().fg(if on { p.mint } else { p.muted }),
            );
        };
        let slot = |y: u16, height: u16| Rect {
            y: r.y + y,
            height,
            ..cut(r, 6, r.width)
        };
        let mut y = 1 + gap;
        name(f, y, "Name", !self.in_text);
        let field = slot(y, 1);
        paint(f, field, if self.in_text { p.base } else { p.rule });
        self.name.draw(f, inset(field, 1, 0), !self.in_text, p.text);
        layout.add(field, Action::Quick(QuickAction::Field(false)));
        y += 1 + gap;
        name(f, y, "Text", self.in_text);
        let field = slot(y, r.height - y - 4 - gap);
        paint(f, field, if self.in_text { p.rule } else { p.base });
        let mut area = self.text.clone();
        area.set_style(Style::new().fg(p.text));
        area.set_cursor_line_style(Style::new());
        area.set_cursor_style(if self.in_text {
            Style::new().fg(p.base).bg(p.mint)
        } else {
            Style::new()
        });
        f.render_widget(&area, inset(field, 1, 0));
        if self.text.is_empty() {
            let at = inset(field, 2, 0);
            row(
                f,
                at,
                0,
                "cargo test --manifest-path {worktree}/Cargo.toml".fg(p.muted),
            );
        }
        layout.add(field, Action::Quick(QuickAction::Field(true)));
        y = field.bottom() - r.y + gap;
        name(f, y, "Goes", false);
        let line = slot(y, 1);
        let mut x = 0;
        for run in Run::ALL {
            let width = run.name().width() as u16 + 2;
            let action = Action::Quick(QuickAction::Runs(run));
            layout.button(f, cut(line, x, width), run.name(), self.run == run, action);
            x += width;
        }
        y += 1;
        name(f, y, "For", false);
        let line = slot(y, 1);
        for (x, width, title, here) in [
            (0, 14, "All projects", false),
            (14, 14, "This project", true),
        ] {
            let action = Action::Quick(QuickAction::Here(here));
            layout.button(f, cut(line, x, width), title, self.here == here, action);
        }
        let (note, ink) = match &self.message {
            Some(message) => (clean(message), p.red),
            None => (
                "{worktree} {branch} {file} are filled in, quoted for a shell.".into(),
                p.muted,
            ),
        };
        row(f, strip(r, r.height - 2), 0, fit(&note, r.width).fg(ink));
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let save = cut(bar, bar.width.saturating_sub(14), 14);
        layout.shortcut(f, save, "Enter", "Save", true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        let result = match event {
            Event::Key(k) => self.key(k),
            Event::Paste(text) => self.paste(&text),
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                match app.layout.hit((m.column, m.row).into()) {
                    Some(action) => self.click(action),
                    None => return Ok(Flow::Stay),
                }
            }
            _ => return Ok(Flow::Stay),
        };
        self.message = result.as_ref().err().cloned();
        Ok(result.unwrap_or(Flow::Stay))
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
