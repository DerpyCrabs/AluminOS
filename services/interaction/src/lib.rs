#![no_std]
#![forbid(unsafe_code)]
//! System-owned text composition and UTF-8 clipboard, using direct typed calls.
//! One long-lived instance belongs to the system focus owner. See README.md for
//! dispatch/selection ownership and native frontend integration requirements.
extern crate alloc;

use alloc::{string::String, vec, vec::Vec};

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

/// System-selected composition engine. PinyinTest is a small deterministic test
/// dictionary, not a general Chinese input method or candidate selector.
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
    generation: u64,
    text: Option<String>,
    history: Vec<(u64, String)>,
}
impl Clipboard {
    pub const fn new() -> Self {
        Self { generation: 0, text: None, history: Vec::new() }
    }
    pub fn set(&mut self, text: String) {
        self.generation = self.generation.saturating_add(1);
        const MAX_BYTES: usize = 64 * 1024 * 1024;
        if text.len() <= MAX_BYTES && self.generation < u64::MAX {
            self.history.retain(|(_, previous)| previous != &text);
            let mut retained = text.len();
            let count = self.history.iter().take(31).take_while(|(_, item)| {
                retained += item.len();
                retained <= MAX_BYTES
            }).count();
            self.history.truncate(count);
            self.history.insert(0, (self.generation, text.clone()));
        }
        self.text = Some(text);
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn set_if_current(&mut self, generation: u64, text: String) -> Option<u64> {
        if self.generation != generation || generation >= u64::MAX - 1 {
            return None;
        }
        // Expiring password-manager writes must never enter clipboard history.
        self.generation += 1;
        self.text = Some(text);
        Some(self.generation)
    }
    pub fn history_preview(&self, index: usize) -> Option<(u64, String)> {
        let (id, text) = self.history.get(index)?;
        let preview = text.chars().take(100).map(|c| if c.is_control() { ' ' } else { c }).collect();
        Some((*id, preview))
    }

    pub fn restore_history(&mut self, id: u64) -> bool {
        let Some((_, text)) = self.history.iter().find(|(entry, _)| *entry == id) else { return false; };
        let text = text.clone();
        self.set(text);
        true
    }

    pub fn clear_if_current(&mut self, generation: u64) {
        if generation != 0 && generation == self.generation {
            self.clear();
        }
    }
    pub fn paste(&self) -> Option<String> {
        self.text.clone()
    }
    pub fn clear(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.text = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemNotice {
    NetworkConnected,
    NetworkDisconnected,
}

#[derive(Default)]
pub struct Notifications {
    history: Vec<(u64, SystemNotice)>,
    revision: u64,
    quiet: bool,
    online: Option<bool>,
    toast: Option<(u64, u64)>,
}

impl Notifications {
    pub const fn new() -> Self {
        Self { history: Vec::new(), revision: 0, quiet: false, online: None, toast: None }
    }

    pub fn observe_network(&mut self, online: bool, now_ms: u64) {
        if self.toast.is_some_and(|(_, until)| now_ms >= until) { self.toast = None; self.revision += 1; }
        if self.online.replace(online).is_some_and(|previous| previous != online) {
            self.revision += 1;
            if self.history.len() == 64 { self.history.remove(0); }
            let event = if online { SystemNotice::NetworkConnected } else { SystemNotice::NetworkDisconnected };
            self.history.push((self.revision, event));
            if !self.quiet { self.toast = Some((self.revision, now_ms.saturating_add(4500))); }
        }
    }

    pub fn revision(&self) -> u64 { self.revision }
    pub fn toast(&self) -> Option<u64> { self.toast.map(|(id, _)| id) }
    pub fn quiet(&self) -> bool { self.quiet }
    pub fn entries(&self) -> impl Iterator<Item = (u64, SystemNotice)> + '_ {
        self.history.iter().rev().copied()
    }
    pub fn toggle_quiet(&mut self) { self.quiet = !self.quiet; if self.quiet { self.toast = None; } self.revision += 1; }
    pub fn clear(&mut self) { self.history.clear(); self.toast = None; self.revision += 1; }
    pub fn dismiss(&mut self, id: u64) -> bool {
        let Some(index) = self.history.iter().position(|(key, _)| *key == id) else { return false };
        self.history.remove(index);
        if self.toast() == Some(id) { self.toast = None; }
        self.revision += 1;
        true
    }
}

/// System focus and composition. Caller serializes access using ordinary
/// exclusive ownership; no internal callbacks, queues, or dispatchers.
/// Preedit is bounded to 32 ASCII spelling bytes or one accent; <= 2 actions.
#[derive(Default)]
pub struct Interaction {
    generation: u64,
    focused: Option<SessionId>,
    acute: bool,
    input_method: InputMethod,
    pinyin: String,
    clipboard: Clipboard,
    notifications: Notifications,
}
impl Interaction {
    pub const fn new() -> Self {
        Self {
            generation: 0,
            focused: None,
            acute: false,
            input_method: InputMethod::Latin,
            pinyin: String::new(),
            clipboard: Clipboard::new(),
            notifications: Notifications::new(),
        }
    }

    pub fn notifications(&mut self) -> &mut Notifications { &mut self.notifications }

    pub fn clipboard(&mut self) -> &mut Clipboard {
        &mut self.clipboard
    }

    /// Every Some acquisition is fresh, even for the same client. Exhaustion
    /// leaves focus/composition unchanged and never reuses a generation.
    pub fn focus(&mut self, client: Option<ClientId>) -> Result<FocusChange, Error> {
        let session = match client {
            Some(client) => Some(SessionId {
                client,
                generation: self
                    .generation
                    .checked_add(1)
                    .ok_or(Error::SessionExhausted)?,
            }),
            None => None,
        };
        let cancelled = if self.acute || !self.pinyin.is_empty() {
            self.focused.map(|session| Edit {
                session,
                action: Action::Cancel,
            })
        } else {
            None
        };
        self.acute = false;
        self.pinyin.clear();
        self.focused = session;
        if let Some(session) = session {
            self.generation = session.generation;
        }
        Ok(FocusChange { session, cancelled })
    }

    pub fn input_method(&self) -> InputMethod {
        self.input_method
    }

    /// Shell selection after focus moves to the keyboard menu. An outstanding
    /// preedit still belongs to its frontend until it receives cancellation.
    pub fn select_idle_input_method(&mut self, method: InputMethod) -> bool {
        if self.input_method == method { return true; }
        if self.acute || !self.pinyin.is_empty() { return false; }
        self.input_method = method;
        true
    }

    /// Called by the system focus owner. Apply the returned cancellation before
    /// another event; changing engines never commits old preedit. The selected
    /// engine survives focus changes, but its pending spelling does not.
    pub fn set_input_method(
        &mut self,
        session: SessionId,
        method: InputMethod,
    ) -> Result<Vec<Edit>, Error> {
        self.validate(session)?;
        if method == self.input_method {
            return Ok(Vec::new());
        }
        let edits = self.cancel(session)?;
        self.input_method = method;
        Ok(edits)
    }

    pub fn is_current(&self, session: SessionId) -> bool {
        self.focused == Some(session)
    }
    fn validate(&self, session: SessionId) -> Result<(), Error> {
        if self.is_current(session) {
            Ok(())
        } else {
            Err(Error::StaleSession)
        }
    }
    fn one(session: SessionId, action: Action) -> Vec<Edit> {
        vec![Edit { session, action }]
    }

    pub fn cancel(&mut self, session: SessionId) -> Result<Vec<Edit>, Error> {
        self.validate(session)?;
        let pending = self.acute || !self.pinyin.is_empty();
        self.acute = false;
        self.pinyin.clear();
        if pending {
            Ok(Self::one(session, Action::Cancel))
        } else {
            Ok(Vec::new())
        }
    }

    /// Accept the pending accent or pinyin spelling; idle is empty.
    pub fn commit(&mut self, session: SessionId) -> Result<Vec<Edit>, Error> {
        self.validate(session)?;
        if !self.pinyin.is_empty() {
            let spelling = core::mem::take(&mut self.pinyin);
            // Unknown spelling is preserved literally, never silently dropped.
            let text = match spelling.as_str() {
                "ni" => "你",
                "hao" => "好",
                "nihao" => "你好",
                "zhong" => "中",
                "guo" => "国",
                "zhongguo" => "中国",
                "wo" => "我",
                "shi" => "是",
                "xiexie" => "谢谢",
                _ => return Ok(Self::one(session, Action::Commit(spelling))),
            };
            return Ok(Self::one(session, Action::Commit(String::from(text))));
        }
        if core::mem::take(&mut self.acute) {
            Ok(Self::one(session, Action::Commit(String::from("´"))))
        } else {
            Ok(Vec::new())
        }
    }

    pub fn key(&mut self, session: SessionId, event: KeyEvent) -> Result<Vec<Edit>, Error> {
        self.validate(session)?;
        if event.state == KeyState::Released {
            return Ok(Vec::new());
        }
        let m = event.modifiers;
        // Validate before any mutation, including when a shortcut is suppressed.
        let printable = match event.key {
            Key::Us(label) => Some(us_character(label, m)?),
            _ => None,
        };
        if m.control && !m.alt && !m.meta {
            let request = match event.key {
                Key::Us('c') => Some(ClipboardRequest::Copy),
                Key::Us('x') => Some(ClipboardRequest::Cut),
                Key::Us('v') => Some(ClipboardRequest::Paste),
                _ => None,
            };
            return Ok(request
                .map(|request| Self::one(session, Action::ClipboardRequest(request)))
                .unwrap_or_default());
        }
        // Minimal US extension: Alt+unshifted apostrophe selects the acute dead key.
        let alt_acute = m.alt && !m.control && !m.meta && !m.shift && event.key == Key::Us('\'');
        if m.control || m.meta || (m.alt && !alt_acute) {
            return Ok(Vec::new());
        }
        if self.input_method == InputMethod::PinyinTest {
            // Latin dead-key extensions do not select a second engine.
            if alt_acute {
                return Ok(Vec::new());
            }
            return self.pinyin_key(session, event.key, printable);
        }
        if event.key == Key::DeadAcute || alt_acute {
            let mut edits = self.commit(session)?;
            self.acute = true;
            edits.push(Edit {
                session,
                action: Action::Preedit(String::from("´")),
            });
            return Ok(edits);
        }
        match event.key {
            Key::Escape => self.cancel(session),
            Key::Backspace if self.acute => self.cancel(session),
            Key::Backspace => Ok(Self::one(session, Action::Backspace)),
            Key::Us(_) => {
                let character = printable.ok_or(Error::InvalidUsKey)?;
                if core::mem::take(&mut self.acute) {
                    let text = acute_text(character);
                    Ok(Self::one(session, Action::Commit(text)))
                } else {
                    let mut text = String::new();
                    text.push(character);
                    Ok(Self::one(session, Action::InsertText(text)))
                }
            }
            // The frontend owns submit/focus traversal. Accept composition first.
            Key::Enter | Key::Tab => self.commit(session),
            Key::Other => Ok(Vec::new()),
            Key::DeadAcute => unreachable!(),
        }
    }

    fn pinyin_key(
        &mut self,
        session: SessionId,
        key: Key,
        printable: Option<char>,
    ) -> Result<Vec<Edit>, Error> {
        match key {
            Key::Escape => self.cancel(session),
            Key::Backspace if !self.pinyin.is_empty() => {
                self.pinyin.pop(); // Only lowercase ASCII is retained.
                let action = if self.pinyin.is_empty() {
                    Action::Cancel
                } else {
                    Action::Preedit(self.pinyin.clone())
                };
                Ok(Self::one(session, action))
            }
            Key::Backspace => Ok(Self::one(session, Action::Backspace)),
            Key::Enter | Key::Tab => self.commit(session),
            Key::Us(_) => {
                let character = printable.ok_or(Error::InvalidUsKey)?;
                if character.is_ascii_lowercase() {
                    let mut edits = Vec::new();
                    self.pinyin.push(character);
                    edits.push(Edit {
                        session,
                        action: Action::Preedit(self.pinyin.clone()),
                    });
                    Ok(edits)
                } else if character == ' ' && !self.pinyin.is_empty() {
                    self.commit(session)
                } else {
                    let mut edits = self.commit(session)?;
                    let mut text = String::new();
                    text.push(character);
                    edits.push(Edit {
                        session,
                        action: Action::InsertText(text),
                    });
                    Ok(edits)
                }
            }
            Key::Other | Key::DeadAcute => Ok(Vec::new()),
        }
    }

    /// Caller must own the focused editor and its current selection. Apply the
    /// returned edits in order before any other input, focus, or selection change.
    /// A Cut stores text and REQUESTS deletion; this service has no document to
    /// mutate. Callers unable to edit must not issue Cut/Paste. Failure to apply
    /// deletion leaves a copy, never a reported successful document mutation.
    pub fn command(
        &mut self,
        session: SessionId,
        command: ClipboardCommand,
    ) -> Result<Vec<Edit>, Error> {
        self.validate(session)?;
        match command {
            ClipboardCommand::Copy { selection } => {
                self.clipboard.set(selection);
                Ok(Vec::new())
            }
            ClipboardCommand::Cut { selection } => {
                let mut edits = self.cancel(session)?;
                self.clipboard.set(selection);
                edits.push(Edit {
                    session,
                    action: Action::DeleteSelection,
                });
                Ok(edits)
            }
            ClipboardCommand::Paste => {
                // Unset fails without cancelling preedit; empty is real content.
                let text = self.clipboard.paste().ok_or(Error::ClipboardUnset)?;
                let mut edits = self.cancel(session)?;
                edits.push(Edit {
                    session,
                    action: Action::InsertText(text),
                });
                Ok(edits)
            }
        }
    }
}

fn us_character(label: char, modifiers: Modifiers) -> Result<char, Error> {
    if label.is_ascii_lowercase() {
        return Ok(if modifiers.shift ^ modifiers.caps_lock {
            label.to_ascii_uppercase()
        } else {
            label
        });
    }
    const BASE: &str = "1234567890-=[]\\;',./` ";
    const SHIFT: &str = "!@#$%^&*()_+{}|:\"<>?~ ";
    let index = BASE.find(label).ok_or(Error::InvalidUsKey)?;
    Ok(if modifiers.shift {
        SHIFT.as_bytes()[index] as char
    } else {
        label
    })
}

fn acute_text(character: char) -> String {
    let composed = match character {
        'a' => Some('á'),
        'e' => Some('é'),
        'i' => Some('í'),
        'o' => Some('ó'),
        'u' => Some('ú'),
        'y' => Some('ý'),
        'A' => Some('Á'),
        'E' => Some('É'),
        'I' => Some('Í'),
        'O' => Some('Ó'),
        'U' => Some('Ú'),
        'Y' => Some('Ý'),
        ' ' => Some('´'),
        _ => None,
    };
    let mut text = String::new();
    if let Some(composed) = composed {
        text.push(composed);
    } else {
        text.push('´');
        text.push(character);
    }
    text
}
