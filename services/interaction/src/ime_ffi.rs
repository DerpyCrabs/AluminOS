use crate::{ClientId, Error, InputMethod, Interaction, Modifiers, SessionId};
use alloc::string::String;
use core::{
    mem,
    ops::Range,
    sync::atomic::{AtomicUsize, Ordering},
};

#[allow(unsafe_code)]
pub(super) mod abi {
    include!(concat!(env!("OUT_DIR"), "/interaction_ime_ffi.rs"));
}

const BOUNDARY: u32 = 5;
const SHORT: u32 = 9;

pub(super) fn checked(reply: abi::Reply) -> Result<abi::Reply, Error> {
    match reply.error {
        0 => Ok(reply),
        1 => Err(Error::StaleSession),
        2 => Err(Error::SessionExhausted),
        3 => Err(Error::InvalidUsKey),
        4 => Err(Error::ClipboardUnset),
        8 => panic!("IME allocation failed"),
        code => panic!("unexpected IME error {code}"),
    }
}

// Only read operations may be retried. Reuse the last display buffer when possible.
pub(super) fn read_text(
    text: &mut String,
    read: impl Fn(&mut [u8]) -> abi::Reply,
) -> Result<abi::Reply, Error> {
    let mut bytes = mem::take(text).into_bytes();
    let mut reply = read(&mut bytes);
    if reply.error == SHORT {
        bytes.resize(reply.value, 0);
        reply = read(&mut bytes);
    }
    let reply = checked(reply)?;
    bytes.truncate(reply.value);
    *text = String::from_utf8(bytes).expect("IME UTF-8");
    Ok(reply)
}

// Const constructors can be used in statics. Concurrent first reads publish
// one owner, closing any additional instance before returning.
#[derive(Default)]
pub(super) struct Owner(AtomicUsize);

impl Owner {
    pub(super) const fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    pub(super) fn id(&self) -> usize {
        let id = self.0.load(Ordering::Acquire);
        if id != 0 {
            return id;
        }
        let fresh = checked(abi::ime_open()).expect("open IME").value;
        match self
            .0
            .compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => fresh,
            Err(existing) => {
                abi::ime_close(fresh);
                existing
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let id = *self.0.get_mut();
        if id != 0 {
            abi::ime_close(id);
        }
    }
}

struct EditorHandle {
    owner: usize,
    id: usize,
}

impl Drop for EditorHandle {
    fn drop(&mut self) {
        // Closing the owner also destroys its editors. IDs are never reused.
        abi::ime_editor_destroy(self.owner, self.id);
    }
}

/// Owned snapshot for displays borrowed between calls into the service.
pub struct Snapshot {
    pub text: String,
    pub anchor: usize,
    pub caret: usize,
    pub preedit: String,
    pub captured: Range<usize>,
    pub session: Option<SessionId>,
}

pub struct Document {
    client: ClientId,
    handle: Option<EditorHandle>,
    view: Snapshot,
}

impl Document {
    pub fn new(client: ClientId, text: String) -> Self {
        let end = text.len();
        Self {
            client,
            handle: None,
            view: Snapshot {
                text,
                anchor: end,
                caret: end,
                preedit: String::new(),
                captured: 0..0,
                session: None,
            },
        }
    }

    pub fn view(&self) -> &Snapshot {
        &self.view
    }

    fn id(&self, owner: usize) -> usize {
        self.handle
            .as_ref()
            .filter(|h| h.owner == owner)
            .map_or(0, |h| h.id)
    }

    fn attach(&mut self, session: Option<SessionId>) {
        self.view.session = session;
        self.view.preedit.clear();
    }

    fn finish(&mut self, reply: abi::Reply, refresh: bool) -> Result<(), Error> {
        if reply.error == 1 {
            self.attach(None);
        }
        checked(reply)?;
        if refresh {
            let h = self.handle.as_ref().expect("active editor");
            let doc = read_text(&mut self.view.text, |dst| {
                abi::ime_display(h.owner, h.id, 0, dst)
            })?;
            self.view.anchor = doc.a;
            self.view.caret = doc.b;
            let draft = read_text(&mut self.view.preedit, |dst| {
                abi::ime_display(h.owner, h.id, 1, dst)
            })?;
            self.view.captured = draft.a..draft.b;
        }
        Ok(())
    }

    fn edit(
        &mut self,
        system: &mut Interaction,
        op: u32,
        a: usize,
        b: usize,
    ) -> Result<abi::Reply, Error> {
        let owner = system.id();
        let id = self.id(owner);
        if id == 0 {
            self.attach(None);
            return Err(Error::StaleSession);
        }
        Ok(abi::ime_editor_edit(owner, id, op, a, b))
    }

    /// False means the selection is not on scalar boundaries.
    pub fn select(
        &mut self,
        system: &mut Interaction,
        anchor: usize,
        caret: usize,
    ) -> Result<bool, Error> {
        let reply = self.edit(system, 0, anchor, caret)?;
        if reply.error == BOUNDARY {
            return Ok(false);
        }
        self.finish(reply, true)?;
        Ok(true)
    }

    pub fn set_input_method(
        &mut self,
        system: &mut Interaction,
        method: InputMethod,
    ) -> Result<(), Error> {
        let reply = self.edit(system, 1, method as usize, 0)?;
        self.finish(reply, true)
    }

    pub fn cancel(&mut self, system: &mut Interaction) -> Result<(), Error> {
        let reply = self.edit(system, 2, 0, 0)?;
        self.finish(reply, true)
    }

    pub fn commit(&mut self, system: &mut Interaction) -> Result<(), Error> {
        let reply = self.edit(system, 3, 0, 0)?;
        self.finish(reply, true)
    }
}

pub fn focus(
    system: &mut Interaction,
    previous: Option<&mut Document>,
    next: Option<&mut Document>,
) -> Result<(), Error> {
    let owner = system.id();
    let old = previous.as_ref().map_or(0, |doc| doc.id(owner));
    let mut new = next.as_ref().map_or(0, |doc| doc.id(owner));
    let mut created = None;
    if let Some(doc) = next.as_ref().filter(|_| new == 0) {
        new = checked(abi::ime_editor_new(
            owner,
            doc.client.0 as usize,
            doc.view.text.as_bytes(),
        ))?
        .value;
        created = Some(EditorHandle { owner, id: new });
    }
    let reply = checked(abi::ime_editor_focus(owner, old, new))?;
    if let Some(doc) = previous {
        doc.attach(None);
    }
    if let Some(doc) = next {
        if let Some(handle) = created {
            doc.handle = Some(handle);
            // An editor moved to another service retains its selection.
            let view = &doc.view;
            if view.anchor != view.text.len() || view.caret != view.text.len() {
                checked(abi::ime_editor_edit(owner, new, 0, view.anchor, view.caret))?;
            }
        }
        doc.attach(Some(SessionId {
            client: doc.client,
            generation: reply.value as u64,
        }));
    }
    Ok(())
}

pub fn handle(
    system: &mut Interaction,
    editor: Option<&mut Document>,
    key: u32,
    state: u32,
    modifiers: &mut Modifiers,
) -> Result<(), Error> {
    let owner = system.id();
    let id = editor.as_ref().map_or(0, |doc| doc.id(owner));
    let reply = abi::ime_handle(owner, id, key, state);
    let bits = checked(abi::ime_display(owner, 0, 3, &mut []))?.kind;
    *modifiers = Modifiers {
        shift: bits & 1 != 0,
        control: bits & 2 != 0,
        alt: bits & 4 != 0,
        meta: bits & 8 != 0,
        caps_lock: bits & 16 != 0,
    };
    if let Some(doc) = editor {
        if id == 0 {
            doc.attach(None);
            return Err(Error::StaleSession);
        }
        doc.finish(reply, state != 1)
    } else {
        checked(reply).map(|_| ())
    }
}
