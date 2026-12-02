#![no_std]
//! Synchronous C ABI adapter borrowing the system's single Interaction owner.
extern crate alloc;
use alloc::{boxed::Box, string::String, vec::Vec};
use aluminos_interaction as system;
use core::{
    cell::UnsafeCell,
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub client: u64,
    pub generation: u64,
}
impl From<system::SessionId> for Session {
    fn from(s: system::SessionId) -> Self {
        Self {
            client: s.client().0,
            generation: s.generation(),
        }
    }
}
#[repr(C)]
pub struct OwnedText {
    pub data: *const u8,
    pub size: usize,
    pub owner: *mut c_void,
    pub release: Option<unsafe extern "C" fn(*mut c_void)>,
}
#[repr(C)]
pub struct Edit {
    pub session: Session,
    pub action: u32,
    pub clipboard_command: u32,
    pub text: *const u8,
    pub text_size: usize,
}
#[repr(C)]
pub struct Edits {
    pub edits: *const Edit,
    pub count: usize,
    pub owner: *mut c_void,
    pub release: Option<unsafe extern "C" fn(*mut c_void)>,
}
impl Edits {
    pub const fn empty() -> Self {
        Self {
            edits: ptr::null(),
            count: 0,
            owner: ptr::null_mut(),
            release: None,
        }
    }
}
#[repr(C)]
pub struct Result {
    pub status: u32,
    pub edits: Edits,
}
#[repr(C)]
pub struct FocusResult {
    pub status: u32,
    pub has_session: u32,
    pub session: Session,
    pub cancelled: Edits,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeyEvent {
    pub key: u32,
    pub us_label: u32,
    pub pressed: u32,
    pub modifiers: u32,
}

/// Root-owned integration; no service instance is created by this crate.
/// # Safety
/// `is_owner` must check the actual engine thread/context. `enter_native` must
/// mask the foreign allocator using the real Host guard until Drop. The closure
/// borrows the ONE persistent system Interaction exclusively, synchronously,
/// without callbacks, pumping, yielding or unwinding. No other route may replace
/// that service while sessions live. Fatal must terminate, never unwind.
pub unsafe trait NativeServices: Sync + 'static {
    type Mask;
    fn is_owner(&self) -> bool;
    fn enter_native(&self) -> Self::Mask;
    fn with_interaction<R>(&self, f: impl FnOnce(&mut system::Interaction) -> R) -> R;
    fn fatal(&self) -> !;
}
pub struct Runtime<B: NativeServices> {
    backend: &'static B,
    busy: AtomicBool,
    space_down: AtomicBool,
    session: UnsafeCell<Option<system::SessionId>>,
}
// Session access is serialized by Enter, including foreign release callbacks.
unsafe impl<B: NativeServices> Sync for Runtime<B> {}
struct Enter<'a>(&'a AtomicBool);
impl Drop for Enter<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Batch<B: NativeServices> {
    runtime: &'static Runtime<B>,
    _native: Vec<system::Edit>,
    descriptors: Vec<Edit>,
}
impl<B: NativeServices> Runtime<B> {
    pub const fn new(backend: &'static B) -> Self {
        Self {
            backend,
            busy: AtomicBool::new(false),
            space_down: AtomicBool::new(false),
            session: UnsafeCell::new(None),
        }
    }
    fn enter(&self) -> Enter<'_> {
        if !self.backend.is_owner() || self.busy.swap(true, Ordering::Acquire) {
            self.backend.fatal()
        }
        Enter(&self.busy)
    }
    fn resolve(&self, s: Session) -> core::result::Result<system::SessionId, system::Error> {
        // Called only while Enter is held; never reconstruct opaque Rust IDs.
        unsafe { *self.session.get() }
            .filter(|id| Session::from(*id) == s)
            .ok_or(system::Error::StaleSession)
    }
    fn batch(&'static self, native: Vec<system::Edit>) -> Edits {
        if native.is_empty() {
            return Edits::empty();
        }
        let descriptors = native
            .iter()
            .map(|e| {
                use system::Action::*;
                let (action, command, text) = match &e.action {
                    Preedit(s) => (1, 0, Some(s)),
                    Commit(s) => (2, 0, Some(s)),
                    Cancel => (3, 0, None),
                    InsertText(s) => (4, 0, Some(s)),
                    Backspace => (5, 0, None),
                    DeleteSelection => (6, 0, None),
                    ClipboardRequest(c) => (
                        7,
                        match c {
                            system::ClipboardRequest::Copy => 1,
                            system::ClipboardRequest::Cut => 2,
                            system::ClipboardRequest::Paste => 3,
                        },
                        None,
                    ),
                };
                Edit {
                    session: e.session.into(),
                    action,
                    clipboard_command: command,
                    text: text.map_or(ptr::null(), |s| s.as_ptr()),
                    text_size: text.map_or(0, |s| s.len()),
                }
            })
            .collect();
        let batch = Box::new(Batch {
            runtime: self,
            _native: native,
            descriptors,
        });
        let result = Edits {
            edits: batch.descriptors.as_ptr(),
            count: batch.descriptors.len(),
            owner: Box::into_raw(batch).cast(),
            release: Some(release_batch::<B>),
        };
        result
    }
    fn result(&'static self, r: core::result::Result<Vec<system::Edit>, system::Error>) -> Result {
        match r {
            Ok(v) => Result {
                status: 0,
                edits: self.batch(v),
            },
            Err(e) => Result {
                status: status(e),
                edits: Edits::empty(),
            },
        }
    }
    pub fn focus(&'static self, has_client: u32, client: u64) -> FocusResult {
        let _call = self.enter();
        if has_client > 1 {
            self.backend.fatal()
        }
        let _mask = self.backend.enter_native();
        match self
            .backend
            .with_interaction(|i| i.focus((has_client == 1).then_some(system::ClientId(client))))
        {
            Ok(f) => {
                self.space_down.store(false, Ordering::Relaxed);
                unsafe {
                    *self.session.get() = f.session;
                }
                FocusResult {
                    status: 0,
                    has_session: u32::from(f.session.is_some()),
                    session: f.session.map(Into::into).unwrap_or_default(),
                    cancelled: self.batch(f.cancelled.into_iter().collect()),
                }
            }
            Err(e) => FocusResult {
                status: status(e),
                has_session: 0,
                session: Session::default(),
                cancelled: Edits::empty(),
            },
        }
    }
    pub fn is_current(&self, s: Session) -> u32 {
        let _call = self.enter();
        let _mask = self.backend.enter_native();
        self.resolve(s).map_or(0, |id| {
            self.backend
                .with_interaction(|i| u32::from(i.is_current(id)))
        })
    }
    fn operation(
        &'static self,
        s: Session,
        f: impl FnOnce(
            &mut system::Interaction,
            system::SessionId,
        ) -> core::result::Result<Vec<system::Edit>, system::Error>,
    ) -> Result {
        let _call = self.enter();
        let _mask = self.backend.enter_native();
        self.result(
            self.resolve(s)
                .and_then(|id| self.backend.with_interaction(|i| f(i, id))),
        )
    }
    pub fn commit(&'static self, s: Session) -> Result {
        self.operation(s, |i, id| i.commit(id))
    }
    pub fn cancel(&'static self, s: Session) -> Result {
        self.operation(s, |i, id| i.cancel(id))
    }
    pub fn key(&'static self, s: Session, e: KeyEvent) -> Result {
        // Non-scalar labels and unknown flags violate the C contract; ordinary
        // valid Unicode labels unsuitable for US are handled by the system.
        if e.pressed > 1 || e.modifiers & !31 != 0 {
            self.backend.fatal()
        }
        let key = match e.key {
            1 => {
                system::Key::Us(char::from_u32(e.us_label).unwrap_or_else(|| self.backend.fatal()))
            }
            2 => system::Key::DeadAcute,
            3 => system::Key::Backspace,
            4 => system::Key::Escape,
            5 => system::Key::Enter,
            6 => system::Key::Tab,
            7 => system::Key::Other,
            _ => self.backend.fatal(),
        };
        let m = e.modifiers;
        self.operation(s, |i, id| {
            // Validate the service's actual focus before touching seat state.
            if !i.is_current(id) { return Err(system::Error::StaleSession); }
            if key == system::Key::Us(' ') {
                let held = self.space_down.swap(e.pressed == 1, Ordering::Relaxed);
                if m & !2 == 4 {
                    let mut edits = if e.pressed == 1 && !held {
                        let method = match i.input_method() {
                            system::InputMethod::Latin => system::InputMethod::PinyinTest,
                            system::InputMethod::PinyinTest => system::InputMethod::Latin,
                        };
                        i.set_input_method(id, method)?
                    } else { Vec::new() };
                    // Reserve the chord on both edges and repeats. An explicit
                    // idempotent Cancel prevents the existing C++ adapter from
                    // forwarding an empty Ctrl batch to page shortcuts.
                    if edits.is_empty() {
                        edits.push(system::Edit { session: id, action: system::Action::Cancel });
                    }
                    return Ok(edits);
                }
            }
            i.key(
                id,
                system::KeyEvent {
                    key,
                    state: if e.pressed == 1 {
                        system::KeyState::Pressed
                    } else {
                        system::KeyState::Released
                    },
                    modifiers: system::Modifiers {
                        shift: m & 1 != 0,
                        caps_lock: m & 2 != 0,
                        control: m & 4 != 0,
                        alt: m & 8 != 0,
                        meta: m & 16 != 0,
                    },
                },
            )
        })
    }
    /// # Safety
    /// Selection is an authentic immutable UTF-8 allocation transferred once;
    /// its nonthrowing release callback is valid on this owner thread. The range
    /// remains readable until release. No unwind across the C ABI is permitted.
    pub unsafe fn command(&'static self, s: Session, command: u32, selection: OwnedText) -> Result {
        let _call = self.enter();
        let processed = {
            let _mask = self.backend.enter_native();
            let valid = (1..=3).contains(&command)
                && selection.size <= isize::MAX as usize
                && (selection.size == 0
                    || (!selection.data.is_null()
                        && (selection.data as usize)
                            .checked_add(selection.size)
                            .is_some()))
                && (selection.release.is_some()
                    || (selection.size == 0 && selection.owner.is_null()))
                && (command != 3
                    || (selection.size == 0
                        && selection.owner.is_null()
                        && selection.release.is_none()));
            if !valid {
                None
            } else {
                let bytes = if selection.size == 0 {
                    &[]
                } else {
                    unsafe { core::slice::from_raw_parts(selection.data, selection.size) }
                };
                core::str::from_utf8(bytes).ok().map(|text| {
                    self.result(self.resolve(s).and_then(|id| {
                        self.backend.with_interaction(|i| {
                            i.command(
                                id,
                                match command {
                                    1 => system::ClipboardCommand::Copy {
                                        selection: String::from(text),
                                    },
                                    2 => system::ClipboardCommand::Cut {
                                        selection: String::from(text),
                                    },
                                    _ => system::ClipboardCommand::Paste,
                                },
                            )
                        })
                    }))
                })
            }
        };
        // Foreign allocator/context restored and service borrow ended. Enter
        // remains held: a release callback must not reenter these exports.
        if let Some(release) = selection.release {
            unsafe { release(selection.owner) };
        }
        processed.unwrap_or_else(|| self.backend.fatal())
    }

    pub fn write_clipboard(&self, size: usize, context: *mut c_void, copy: extern "C" fn(*mut c_void, *mut u8, usize)) {
        let _call = self.enter();
        let mut bytes = {
            let _mask = self.backend.enter_native();
            alloc::vec![0; size]
        };
        copy(context, bytes.as_mut_ptr(), bytes.len());
        let _mask = self.backend.enter_native();
        if let Ok(text) = String::from_utf8(bytes) {
            self.backend.with_interaction(|i| i.clipboard().set(text));
        }
    }

    pub fn clipboard_generation(&self) -> u64 {
        let _call = self.enter();
        let _mask = self.backend.enter_native();
        self.backend.with_interaction(|i| i.clipboard().generation())
    }

    pub fn write_secret_clipboard(&self, generation: u64, size: usize, context: *mut c_void, copy: extern "C" fn(*mut c_void, *mut u8, usize)) -> u64 {
        if size > 65536 { return 0; }
        let _call = self.enter();
        let mut bytes = {
            let _mask = self.backend.enter_native();
            alloc::vec![0; size]
        };
        copy(context, bytes.as_mut_ptr(), bytes.len());
        let _mask = self.backend.enter_native();
        String::from_utf8(bytes).ok().and_then(|text|
            self.backend.with_interaction(|i| i.clipboard().set_if_current(generation, text))
        ).unwrap_or(0)
    }

    pub fn clear_secret_clipboard(&self, generation: u64) {
        let _call = self.enter();
        let _mask = self.backend.enter_native();
        self.backend.with_interaction(|i| i.clipboard().clear_if_current(generation));
    }

    pub fn read_clipboard(&self, context: *mut c_void, receive: extern "C" fn(*mut c_void, *const u8, usize)) {
        let _call = self.enter();
        let text = {
            let _mask = self.backend.enter_native();
            self.backend.with_interaction(|i| i.clipboard().paste())
        };
        if let Some(text) = text {
            // The receiver copies into its own allocator before returning.
            receive(context, text.as_ptr(), text.len());
            let _mask = self.backend.enter_native();
            drop(text);
        }
    }


}
unsafe extern "C" fn release_batch<B: NativeServices>(owner: *mut c_void) {
    // Authentic owner returned by batch, consumed exactly once by the caller.
    let runtime = unsafe { (*owner.cast::<Batch<B>>()).runtime };
    let _call = runtime.enter();
    let _mask = runtime.backend.enter_native();
    unsafe { drop(Box::from_raw(owner.cast::<Batch<B>>())) };
}
fn status(e: system::Error) -> u32 {
    match e {
        system::Error::StaleSession => 1,
        system::Error::SessionExhausted => 2,
        system::Error::InvalidUsKey => 3,
        system::Error::ClipboardUnset => 4,
    }
}
pub struct Activation<T: Sync + 'static> {
    pointer: AtomicPtr<T>,
    fatal: fn() -> !,
}
impl<T: Sync> Activation<T> {
    pub const fn new(fatal: fn() -> !) -> Self {
        Self {
            pointer: AtomicPtr::new(ptr::null_mut()),
            fatal,
        }
    }
    pub fn install(&self, runtime: &'static T) {
        if self
            .pointer
            .compare_exchange(
                ptr::null_mut(),
                ptr::from_ref(runtime).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_err()
        {
            (self.fatal)()
        }
    }
    pub fn get(&self) -> &'static T {
        let p = self.pointer.load(Ordering::Acquire);
        if p.is_null() {
            (self.fatal)()
        }
        unsafe { &*p }
    }
}
#[macro_export]
macro_rules! export_browser_interaction {
    ($slot:ident, $backend:ty, $fatal:path) => {
        pub static $slot: $crate::Activation<$crate::Runtime<$backend>> =
            $crate::Activation::new($fatal);
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_interaction_focus(
            has_client: u32,
            client: u64,
        ) -> $crate::FocusResult {
            $slot.get().focus(has_client, client)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_interaction_is_current(s: $crate::Session) -> u32 {
            $slot.get().is_current(s)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_interaction_key(
            s: $crate::Session,
            e: $crate::KeyEvent,
        ) -> $crate::Result {
            $slot.get().key(s, e)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_interaction_commit(
            s: $crate::Session,
        ) -> $crate::Result {
            $slot.get().commit(s)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_interaction_cancel(
            s: $crate::Session,
        ) -> $crate::Result {
            $slot.get().cancel(s)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_clipboard_write(size: usize, context: *mut core::ffi::c_void,
            copy: extern "C" fn(*mut core::ffi::c_void, *mut u8, usize)) {
            $slot.get().write_clipboard(size, context, copy)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_clipboard_generation() -> u64 {
            $slot.get().clipboard_generation()
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_clipboard_write_secret(generation: u64, size: usize, context: *mut core::ffi::c_void,
            copy: extern "C" fn(*mut core::ffi::c_void, *mut u8, usize)) -> u64 {
            $slot.get().write_secret_clipboard(generation, size, context, copy)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_clipboard_clear_secret(generation: u64) {
            $slot.get().clear_secret_clipboard(generation)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_clipboard_read(context: *mut core::ffi::c_void,
            receive: extern "C" fn(*mut core::ffi::c_void, *const u8, usize)) {
            $slot.get().read_clipboard(context, receive)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_interaction_command(
            s: $crate::Session,
            c: u32,
            t: $crate::OwnedText,
        ) -> $crate::Result {
            unsafe { $slot.get().command(s, c, t) }
        }
    };
}
