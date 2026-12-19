#![no_std]
#![forbid(unsafe_code)]
//! Native editable text; the caller retains one system Interaction and seat TextInput.
extern crate alloc;
use alloc::string::String;
use aluminos_input::{Event, Key, KeyState};
use aluminos_interaction::{
    self as interaction, ClientId, Interaction, Modifiers, SessionId, ime_ffi,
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

pub struct Editor(ime_ffi::Document);

impl Editor {
    pub fn new(client: ClientId, text: String) -> Self {
        Self(ime_ffi::Document::new(client, text))
    }

    pub fn display(&self) -> Display<'_> {
        let view = self.0.view();
        Display {
            text: &view.text,
            caret: view.caret,
            anchor: view.anchor,
            selection: view.anchor.min(view.caret)..view.anchor.max(view.caret),
            preedit: (!view.preedit.is_empty()).then(|| Preedit {
                text: &view.preedit,
                replacement: view.captured.clone(),
            }),
        }
    }

    pub fn session(&self) -> Option<SessionId> {
        self.0.view().session
    }

    /// Pointer hit testing may call this with scalar-aligned byte offsets.
    /// Validation occurs before cancellation; an invalid range changes nothing.
    pub fn select(
        &mut self,
        system: &mut Interaction,
        anchor: usize,
        caret: usize,
    ) -> Result<(), Error> {
        if self.0.select(system, anchor, caret)? {
            Ok(())
        } else {
            Err(Error::InvalidBoundary)
        }
    }

    pub fn set_input_method(
        &mut self,
        system: &mut Interaction,
        method: interaction::InputMethod,
    ) -> Result<(), Error> {
        self.0.set_input_method(system, method).map_err(Into::into)
    }

    pub fn cancel(&mut self, system: &mut Interaction) -> Result<(), Error> {
        self.0.cancel(system).map_err(Into::into)
    }

    pub fn commit(&mut self, system: &mut Interaction) -> Result<(), Error> {
        self.0.commit(system).map_err(Into::into)
    }
}

/// One per input seat, shared across focus transitions.
#[derive(Default)]
pub struct TextInput {
    modifiers: Modifiers,
}

impl TextInput {
    pub const fn new() -> Self {
        Self {
            modifiers: Modifiers {
                shift: false,
                control: false,
                alt: false,
                meta: false,
                caps_lock: false,
            },
        }
    }

    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Pass the actual old editor, if alive, to clear its borrowed display state.
    /// Reacquire the same editor using previous=None, next=Some(editor).
    pub fn focus(
        &mut self,
        system: &mut Interaction,
        previous: Option<&mut Editor>,
        next: Option<&mut Editor>,
    ) -> Result<(), Error> {
        ime_ffi::focus(system, previous.map(|e| &mut e.0), next.map(|e| &mut e.0))
            .map_err(Into::into)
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
        let (key, state) = match event {
            Event::Resynchronize => (0x110014, 0),
            Event::Key { key, state } => (
                key_code(key),
                match state {
                    KeyState::Pressed => 0,
                    KeyState::Released => 1,
                    KeyState::Repeat => 2,
                },
            ),
            _ => return Ok(()),
        };
        ime_ffi::handle(
            system,
            editor.map(|e| &mut e.0),
            key,
            state,
            &mut self.modifiers,
        )
        .map_err(Into::into)
    }
}

fn key_code(key: Key) -> u32 {
    match key {
        Key::Us(c) => c as u32,
        Key::Backspace => 0x110001,
        Key::Escape => 0x110002,
        Key::Enter => 0x110003,
        Key::Tab => 0x110004,
        Key::Left => 0x110006,
        Key::Right => 0x110007,
        Key::Home => 0x110008,
        Key::End => 0x110009,
        Key::Delete => 0x11000a,
        Key::LeftShift => 0x11000b,
        Key::RightShift => 0x11000c,
        Key::LeftControl => 0x11000d,
        Key::RightControl => 0x11000e,
        Key::LeftAlt => 0x11000f,
        Key::RightAlt => 0x110010,
        Key::LeftMeta => 0x110011,
        Key::RightMeta => 0x110012,
        Key::CapsLock => 0x110013,
        _ => 0x110005,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_survives_owner_and_keeps_selection_on_rebind() {
        let mut editor = Editor::new(ClientId(u64::MAX), "a🙂b".into());
        let mut input = TextInput::new();
        {
            let mut first = Interaction::new();
            input.focus(&mut first, None, Some(&mut editor)).unwrap();
            editor.select(&mut first, 5, 1).unwrap();
        }
        let mut second = Interaction::new();
        assert_eq!(editor.commit(&mut second), Err(Error::StaleSession));
        input.focus(&mut second, None, Some(&mut editor)).unwrap();
        assert_eq!(editor.display().selection, 1..5);
        input
            .handle(
                &mut second,
                Some(&mut editor),
                Event::Key {
                    key: Key::Us('x'),
                    state: KeyState::Pressed,
                },
            )
            .unwrap();
        assert_eq!(editor.display().text, "axb");
        let session = editor.session().unwrap();
        drop(editor);
        assert!(!second.is_current(session));
    }

    #[test]
    fn input_observes_modifiers_before_stale_validation() {
        let mut system = Interaction::new();
        let mut input = TextInput::new();
        let mut editor = Editor::new(ClientId(1), String::new());
        assert_eq!(
            input.handle(
                &mut system,
                Some(&mut editor),
                Event::Key {
                    key: Key::RightShift,
                    state: KeyState::Pressed,
                }
            ),
            Err(Error::StaleSession)
        );
        assert!(input.modifiers().shift);
        input
            .handle(&mut system, None, Event::Resynchronize)
            .unwrap();
        assert_eq!(input.modifiers(), Modifiers::default());
    }
}
