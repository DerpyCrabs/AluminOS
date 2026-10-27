#![no_std]
#![forbid(unsafe_code)]
//! Native editable text; the caller retains one system Interaction and seat TextInput.
extern crate alloc;
use alloc::{string::String, vec::Vec};
use aluminos_input::{Event, Key, KeyState};
use aluminos_interaction::{
    self as interaction, Action, ClientId, ClipboardCommand, ClipboardRequest, Edit, Interaction,
    Modifiers, SessionId,
};
use core::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    StaleSession,
    InvalidBoundary,
    Interaction(interaction::Error),
}
impl From<interaction::Error> for Error {
    fn from(error: interaction::Error) -> Self {
        match error {
            interaction::Error::StaleSession => Self::StaleSession,
            other => Self::Interaction(other),
        }
    }
}

/// All positions are UTF-8 byte offsets on Unicode scalar boundaries.
pub struct Display<'a> {
    pub text: &'a str,
    pub caret: usize,
    pub anchor: usize,
    pub selection: Range<usize>,
    pub preedit: Option<Preedit<'a>>,
}
pub struct Preedit<'a> {
    pub text: &'a str,
    pub replacement: Range<usize>,
}
struct Composition {
    text: String,
    replacement: Range<usize>,
}
pub struct Editor {
    client: ClientId,
    session: Option<SessionId>,
    text: String,
    caret: usize,
    anchor: usize,
    preedit: Option<Composition>,
}
impl Editor {
    pub fn new(client: ClientId, text: String) -> Self {
        let end = text.len();
        Self {
            client,
            session: None,
            text,
            caret: end,
            anchor: end,
            preedit: None,
        }
    }
    pub fn display(&self) -> Display<'_> {
        Display {
            text: &self.text,
            caret: self.caret,
            anchor: self.anchor,
            selection: self.selection(),
            preedit: self.preedit.as_ref().map(|p| Preedit {
                text: &p.text,
                replacement: p.replacement.clone(),
            }),
        }
    }
    pub fn session(&self) -> Option<SessionId> {
        self.session
    }
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    fn validate(&mut self, system: &Interaction) -> Result<SessionId, Error> {
        if let Some(session) = self.session.filter(|s| system.is_current(*s)) {
            return Ok(session);
        }
        self.detach();
        Err(Error::StaleSession)
    }
    fn detach(&mut self) {
        self.session = None;
        self.preedit = None;
    }
    /// Pointer hit testing may call this with scalar-aligned byte offsets.
    /// Validation occurs before cancellation; an invalid range changes nothing.
    pub fn select(
        &mut self,
        system: &mut Interaction,
        anchor: usize,
        caret: usize,
    ) -> Result<(), Error> {
        let session = self.validate(system)?;
        if !self.text.is_char_boundary(anchor) || !self.text.is_char_boundary(caret) {
            return Err(Error::InvalidBoundary);
        }
        let edits = system.cancel(session)?;
        self.apply(system, edits)?;
        self.anchor = anchor;
        self.caret = caret;
        Ok(())
    }
    /// The system focus owner selects an engine and synchronously clears any
    /// old preedit. The editor owns no dictionary or composition implementation.
    pub fn set_input_method(
        &mut self,
        system: &mut Interaction,
        method: interaction::InputMethod,
    ) -> Result<(), Error> {
        let session = self.validate(system)?;
        let edits = system.set_input_method(session, method)?;
        self.apply(system, edits)
    }

    pub fn cancel(&mut self, system: &mut Interaction) -> Result<(), Error> {
        let session = self.validate(system)?;
        let edits = system.cancel(session)?;
        self.apply(system, edits)
    }
    pub fn commit(&mut self, system: &mut Interaction) -> Result<(), Error> {
        let session = self.validate(system)?;
        let edits = system.commit(session)?;
        self.apply(system, edits)
    }
    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.caret = range.start + text.len();
        self.anchor = self.caret;
        self.text.replace_range(range, text);
    }
    fn previous(&self, at: usize) -> usize {
        self.text[..at]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }
    fn next(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }
    fn apply(&mut self, system: &mut Interaction, edits: Vec<Edit>) -> Result<(), Error> {
        for edit in edits {
            if self.validate(system)? != edit.session {
                return Err(Error::StaleSession);
            }
            match edit.action {
                Action::Preedit(text) => {
                    let replacement = self
                        .preedit
                        .as_ref()
                        .map_or_else(|| self.selection(), |p| p.replacement.clone());
                    self.preedit = Some(Composition { text, replacement });
                }
                Action::Cancel => self.preedit = None,
                Action::Commit(text) => {
                    let range = self
                        .preedit
                        .take()
                        .map_or_else(|| self.selection(), |p| p.replacement);
                    self.replace(range, &text);
                }
                Action::InsertText(text) => self.replace(self.selection(), &text),
                Action::DeleteSelection => self.replace(self.selection(), ""),
                Action::Backspace => {
                    let mut range = self.selection();
                    if range.is_empty() {
                        range.start = self.previous(range.start);
                    }
                    self.replace(range, "");
                }
                Action::ClipboardRequest(request) => {
                    let range = self.selection();
                    // Copy/cut without selection are no-ops and preserve clipboard.
                    if range.is_empty() && request != ClipboardRequest::Paste {
                        continue;
                    }
                    let command = match request {
                        ClipboardRequest::Copy => ClipboardCommand::Copy {
                            selection: String::from(&self.text[range]),
                        },
                        ClipboardRequest::Cut => ClipboardCommand::Cut {
                            selection: String::from(&self.text[range]),
                        },
                        ClipboardRequest::Paste => ClipboardCommand::Paste,
                    };
                    let result = system.command(edit.session, command)?;
                    self.apply(system, result)?;
                }
            }
        }
        Ok(())
    }
}

/// One per input seat, shared across focus transitions. Owns no IME or clipboard.
#[derive(Default)]
pub struct TextInput {
    held: [bool; 8],
    caps_lock: bool,
    caps_down: bool,
    space_down: bool,
}
impl TextInput {
    pub const fn new() -> Self {
        Self {
            held: [false; 8],
            caps_lock: false,
            caps_down: false,
            space_down: false,
        }
    }
    pub fn modifiers(&self) -> Modifiers {
        Modifiers {
            shift: self.held[0] || self.held[1],
            control: self.held[2] || self.held[3],
            alt: self.held[4] || self.held[5],
            meta: self.held[6] || self.held[7],
            caps_lock: self.caps_lock,
        }
    }
    /// Pass the actual old editor, if alive, to clear its borrowed display state.
    /// Reacquire the same editor using previous=None, next=Some(editor).
    pub fn focus(
        &mut self,
        system: &mut Interaction,
        previous: Option<&mut Editor>,
        next: Option<&mut Editor>,
    ) -> Result<(), Error> {
        let change = system.focus(next.as_ref().map(|e| e.client))?;
        if let Some(old) = previous {
            old.detach();
        }
        if let Some(new) = next {
            new.preedit = None;
            new.session = change.session;
        }
        Ok(())
    }
    /// Feed every seat event, including while no editor is focused. Pointer
    /// events are ignored: the scene owner performs hit testing and calls select.
    /// Enter/Tab accept composition; submission/traversal stays with the caller.
    pub fn handle(
        &mut self,
        system: &mut Interaction,
        editor: Option<&mut Editor>,
        event: Event,
    ) -> Result<(), Error> {
        if event == Event::Resynchronize {
            *self = Self::new();
            if let Some(editor) = editor {
                editor.cancel(system)?;
            }
            return Ok(());
        }
        let Event::Key { key, state } = event else {
            return Ok(());
        };
        let index = match key {
            Key::LeftShift => Some(0),
            Key::RightShift => Some(1),
            Key::LeftControl => Some(2),
            Key::RightControl => Some(3),
            Key::LeftAlt => Some(4),
            Key::RightAlt => Some(5),
            Key::LeftMeta => Some(6),
            Key::RightMeta => Some(7),
            _ => None,
        };
        if let Some(i) = index {
            self.held[i] = state != KeyState::Released;
        }
        if key == Key::CapsLock {
            if state == KeyState::Pressed && !self.caps_down {
                self.caps_lock = !self.caps_lock;
            }
            self.caps_down = state != KeyState::Released;
        }
        let fresh_space = key == Key::Us(' ') && state == KeyState::Pressed && !self.space_down;
        if key == Key::Us(' ') { self.space_down = state != KeyState::Released; }
        let Some(editor) = editor else {
            return Ok(());
        };
        let session = editor.validate(system)?;
        let m = self.modifiers();
        // Seat-owned mode switch; repeats and duplicate presses never toggle.
        if m.control && !m.alt && !m.meta && !m.shift && key == Key::Us(' ') {
            if fresh_space {
                let method = match system.input_method() {
                    interaction::InputMethod::Latin => interaction::InputMethod::PinyinTest,
                    interaction::InputMethod::PinyinTest => interaction::InputMethod::Latin,
                };
                editor.set_input_method(system, method)?;
            }
            return Ok(());
        }
        if state != KeyState::Released {
            if m.control && !m.alt && !m.meta && key == Key::Us('a') {
                return editor.select(system, 0, editor.text.len());
            }
            if !m.control && !m.alt && !m.meta {
                let range = editor.selection();
                let target = match key {
                    Key::Left => Some(if !m.shift && !range.is_empty() {
                        range.start
                    } else {
                        editor.previous(editor.caret)
                    }),
                    Key::Right => Some(if !m.shift && !range.is_empty() {
                        range.end
                    } else {
                        editor.next(editor.caret)
                    }),
                    Key::Home => Some(0),
                    Key::End => Some(editor.text.len()),
                    _ => None,
                };
                if let Some(caret) = target {
                    return editor.select(
                        system,
                        if m.shift { editor.anchor } else { caret },
                        caret,
                    );
                }
                if key == Key::Delete {
                    editor.cancel(system)?;
                    let mut range = editor.selection();
                    if range.is_empty() {
                        range.end = editor.next(range.end);
                    }
                    editor.replace(range, "");
                    return Ok(());
                }
            }
        }
        let key = match key {
            Key::Us(c) => interaction::Key::Us(c),
            Key::Backspace => interaction::Key::Backspace,
            Key::Escape => interaction::Key::Escape,
            Key::Enter => interaction::Key::Enter,
            Key::Tab => interaction::Key::Tab,
            _ => interaction::Key::Other,
        };
        let edits = system.key(
            session,
            interaction::KeyEvent {
                key,
                state: if state == KeyState::Released {
                    interaction::KeyState::Released
                } else {
                    interaction::KeyState::Pressed
                },
                modifiers: m,
            },
        )?;
        editor.apply(system, edits)
    }
}
