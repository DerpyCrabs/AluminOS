#![no_std]
#![deny(unsafe_code)]
//! System-owned text composition and UTF-8 clipboard, using direct typed calls.
//! One long-lived instance belongs to the system focus owner. See README.md for
//! dispatch/selection ownership and native frontend integration requirements.
extern crate alloc;

#[doc(hidden)]
pub mod ime_ffi;
mod pinyin;

use alloc::{string::String, vec::Vec};
use ime_ffi::{Owner, abi, checked, read_text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientId(pub u64);

/// Opaque focus acquisition identity, scoped to the issuing Interaction instance.
/// Not an access-control capability. Never mix tokens from different instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId {
    client: ClientId,
    generation: u64,
}
impl SessionId {
    pub fn client(self) -> ClientId {
        self.client
    }
    pub fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    StaleSession,
    SessionExhausted,
    InvalidUsKey,
    ClipboardUnset,
}

/// System-selected composition engine. PinyinTest commits the preferred
/// conversion from the embedded Pinyin dictionary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMethod {
    #[default]
    Latin,
    PinyinTest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
    pub caps_lock: bool,
}

/// Driver-translated native keys, never scan codes or device/protocol numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// US unshifted printable key label: lowercase a-z, digits, punctuation, space.
    /// Uppercase and shifted labels are invalid; modifiers select their output.
    Us(char),
    DeadAcute,
    Backspace,
    Escape,
    Enter,
    Tab,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub state: KeyState,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardRequest {
    Copy,
    Cut,
    Paste,
}

/// Caller snapshots its current selection, including an explicitly empty one.
/// Copy/cut do not infer a selection from composition or stored document text.
#[derive(Debug, PartialEq, Eq)]
pub enum ClipboardCommand {
    Copy { selection: String },
    Cut { selection: String },
    Paste,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Replace the transient preedit display, without editing document text.
    Preedit(String),
    /// End preedit and insert this text at its captured selection/anchor.
    Commit(String),
    /// End preedit without editing document text.
    Cancel,
    /// Replace the caller-owned current selection, or insert at its caret.
    InsertText(String),
    /// Caller deletes its selection or preceding editing unit (e.g. grapheme).
    Backspace,
    /// Request deletion of exactly the selection supplied to Cut. Not an ack.
    DeleteSelection,
    /// Caller resolves current selection and invokes command synchronously.
    ClipboardRequest(ClipboardRequest),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub session: SessionId,
    pub action: Action,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusChange {
    pub session: Option<SessionId>,
    /// Deliver to the OLD frontend to clear preedit, even though it lost focus.
    pub cancelled: Option<Edit>,
}

/// Owned UTF-8 text; None is unset, Some("") is a deliberately empty value.
/// Each paste is an independent owned snapshot. Allocations follow alloc policy.
#[derive(Default)]
pub struct Clipboard {
    owner: Owner,
}

impl Clipboard {
    pub const fn new() -> Self {
        Self {
            owner: Owner::new(),
        }
    }

    fn access(&self, op: u32, arg: u64, text: &str) -> u64 {
        checked(abi::ime_clipboard(
            self.owner.id(),
            op,
            arg as usize,
            text.as_bytes(),
            &mut [],
        ))
        .expect("clipboard operation")
        .value as u64
    }

    pub fn set(&mut self, text: String) {
        self.access(1, 0, &text);
    }

    pub fn generation(&self) -> u64 {
        self.access(0, 0, "")
    }

    pub fn set_if_current(&mut self, generation: u64, text: String) -> Option<u64> {
        let id = self.access(2, generation, &text);
        (id != 0).then_some(id)
    }

    pub fn history_preview(&self, index: usize) -> Option<(u64, String)> {
        let mut text = String::new();
        let reply = read_text(&mut text, |dst| {
            abi::ime_clipboard(self.owner.id(), 6, index, &[], dst)
        })
        .expect("clipboard preview");
        (reply.a != 0).then_some((reply.a as u64, text))
    }

    pub fn restore_history(&mut self, id: u64) -> bool {
        self.access(7, id, "") != 0
    }

    pub fn clear_if_current(&mut self, generation: u64) {
        self.access(5, generation, "");
    }

    pub fn paste(&self) -> Option<String> {
        let mut text = String::new();
        match read_text(&mut text, |dst| {
            abi::ime_clipboard(self.owner.id(), 3, 0, &[], dst)
        }) {
            Ok(_) => Some(text),
            Err(Error::ClipboardUnset) => None,
            Err(error) => panic!("clipboard paste failed {error:?}"),
        }
    }

    pub fn clear(&mut self) {
        self.access(4, 0, "");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemNotice {
    NetworkConnected,
    NetworkDisconnected,
}

#[derive(Default)]
pub struct Notifications {
    owner: Owner,
}

impl Notifications {
    pub const fn new() -> Self {
        Self {
            owner: Owner::new(),
        }
    }

    fn access(&self, op: u32, arg: u64) -> abi::Reply {
        checked(abi::ime_notices(self.owner.id(), op, arg as usize))
            .expect("notification operation")
    }

    pub fn observe_network(&mut self, online: bool, now_ms: u64) {
        self.access(1 + online as u32, now_ms);
    }

    pub fn revision(&self) -> u64 {
        self.access(0, 0).value as u64
    }

    pub fn toast(&self) -> Option<u64> {
        let id = self.access(0, 0).a;
        (id != 0).then_some(id as u64)
    }

    pub fn quiet(&self) -> bool {
        self.access(0, 0).kind != 0
    }

    pub fn entries(&self) -> impl Iterator<Item = (u64, SystemNotice)> + '_ {
        (0..self.access(0, 0).b).map(|index| {
            let entry = self.access(6, index as u64);
            let notice = match entry.kind {
                1 => SystemNotice::NetworkDisconnected,
                2 => SystemNotice::NetworkConnected,
                _ => unreachable!("invalid notification"),
            };
            (entry.value as u64, notice)
        })
    }

    pub fn toggle_quiet(&mut self) {
        self.access(3, 0);
    }
    pub fn clear(&mut self) {
        self.access(4, 0);
    }
    pub fn dismiss(&mut self, id: u64) -> bool {
        self.access(5, id).value != 0
    }
}

/// The session, clipboard and its editors share a single service owner.
#[derive(Default)]
pub struct Interaction {
    clipboard: Clipboard,
    notifications: Notifications,
}

impl Interaction {
    pub const fn new() -> Self {
        Self {
            clipboard: Clipboard::new(),
            notifications: Notifications::new(),
        }
    }

    fn id(&self) -> usize {
        self.clipboard.owner.id()
    }

    pub fn notifications(&mut self) -> &mut Notifications {
        &mut self.notifications
    }

    pub fn clipboard(&mut self) -> &mut Clipboard {
        &mut self.clipboard
    }

    /// Every Some acquisition is fresh, even for the same client. Exhaustion
    /// leaves focus/composition unchanged and never reuses a generation.
    pub fn focus(&mut self, client: Option<ClientId>) -> Result<FocusChange, Error> {
        let reply = checked(abi::ime_focus(
            self.id(),
            client.is_some(),
            client.map_or(0, |c| c.0 as usize),
        ))?;
        let session = client.map(|client| SessionId {
            client,
            generation: reply.value as u64,
        });
        let cancelled = (reply.kind != 0).then(|| self.edit(0));
        Ok(FocusChange { session, cancelled })
    }

    pub fn is_current(&self, session: SessionId) -> bool {
        let status = checked(abi::ime_status(self.id())).expect("session status");
        status.value as u64 == session.generation && status.a as u64 == session.client.0
    }

    fn edit(&self, index: usize) -> Edit {
        let mut text = String::new();
        let reply =
            read_text(&mut text, |dst| abi::ime_edit(self.id(), index, dst)).expect("session edit");
        let session = SessionId {
            client: ClientId(reply.a as u64),
            generation: reply.b as u64,
        };
        let action = match reply.kind {
            1 => Action::Preedit(text),
            2 => Action::Commit(text),
            3 => Action::Cancel,
            4 => Action::InsertText(text),
            5 => Action::Backspace,
            6 => Action::DeleteSelection,
            7 => Action::ClipboardRequest(ClipboardRequest::Copy),
            8 => Action::ClipboardRequest(ClipboardRequest::Cut),
            9 => Action::ClipboardRequest(ClipboardRequest::Paste),
            _ => unreachable!("invalid edit"),
        };
        Edit { session, action }
    }

    fn dispatch(
        &mut self,
        session: SessionId,
        op: u32,
        code: u32,
        state: u32,
        mods: u32,
        text: &str,
    ) -> Result<Vec<Edit>, Error> {
        let reply = checked(abi::ime_dispatch(
            self.id(),
            session.client.0 as usize,
            session.generation as usize,
            op,
            code,
            state,
            mods,
            text.as_bytes(),
        ))?;
        Ok((0..reply.value).map(|index| self.edit(index)).collect())
    }

    /// Apply returned edits in order before changing focus or selection.
    pub fn command(
        &mut self,
        session: SessionId,
        command: ClipboardCommand,
    ) -> Result<Vec<Edit>, Error> {
        match command {
            ClipboardCommand::Copy { selection } => self.dispatch(session, 4, 0, 0, 0, &selection),
            ClipboardCommand::Cut { selection } => self.dispatch(session, 5, 0, 0, 0, &selection),
            ClipboardCommand::Paste => self.dispatch(session, 6, 0, 0, 0, ""),
        }
    }
}
