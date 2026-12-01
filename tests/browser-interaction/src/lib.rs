#![cfg_attr(not(test), no_std)]
// Freestanding export probe: these unresolved hooks are supplied by the actual
// kernel integration, never success stubs. This object is not a boot claim.
#[cfg(not(test))]
mod target_probe {
    use aluminos_browser_interaction::*;
    use aluminos_interaction::Interaction;
    unsafe extern "Rust" {
        fn root_is_owner() -> bool;
        fn root_enter_mask();
        fn root_leave_mask();
        fn root_interaction(f: &mut dyn FnMut(&mut Interaction));
        fn root_fatal() -> !;
    }
    pub struct Backend;
    pub struct Mask;
    impl Drop for Mask {
        fn drop(&mut self) {
            unsafe { root_leave_mask() }
        }
    }
    unsafe impl NativeServices for Backend {
        type Mask = Mask;
        fn is_owner(&self) -> bool {
            unsafe { root_is_owner() }
        }
        fn enter_native(&self) -> Mask {
            unsafe { root_enter_mask() };
            Mask
        }
        fn with_interaction<R>(&self, f: impl FnOnce(&mut Interaction) -> R) -> R {
            let mut f = Some(f);
            let mut result = None;
            unsafe {
                root_interaction(&mut |i| {
                    result = Some(f.take().unwrap()(i));
                })
            };
            result.unwrap()
        }
        fn fatal(&self) -> ! {
            fatal()
        }
    }
    fn fatal() -> ! {
        unsafe { root_fatal() }
    }
    export_browser_interaction!(SLOT, Backend, fatal);
}
#[cfg(test)]
mod tests {
    use aluminos_browser_interaction::*;
    use aluminos_interaction::Interaction;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
        sync::{
            Mutex, OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
        thread::ThreadId,
    };
    thread_local! { static MASK: Cell<usize> = const { Cell::new(0) }; }
    static ALLOCS: AtomicUsize = AtomicUsize::new(0);
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    fn masked() -> bool {
        MASK.try_with(|v| v.get() != 0).unwrap_or(false)
    }
    struct Allocator;
    #[global_allocator]
    static ALLOCATOR: Allocator = Allocator;
    unsafe impl GlobalAlloc for Allocator {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let extended = Layout::from_size_align(l.size() + 1, l.align()).unwrap();
            let p = unsafe { System.alloc(extended) };
            if !p.is_null() {
                unsafe { p.add(l.size()).write(u8::from(masked())) };
                if masked() {
                    ALLOCS.fetch_add(1, Ordering::Relaxed);
                }
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            if unsafe { p.add(l.size()).read() } != 0 {
                if !masked() {
                    std::process::abort();
                }
                DROPS.fetch_add(1, Ordering::Relaxed);
            }
            unsafe { System.dealloc(p, Layout::from_size_align(l.size() + 1, l.align()).unwrap()) }
        }
    }
    pub struct Backend {
        owner: OnceLock<ThreadId>,
        interaction: Mutex<Interaction>,
    }
    static BACKEND: Backend = Backend {
        owner: OnceLock::new(),
        interaction: Mutex::new(Interaction::new()),
    };
    static RUNTIME: Runtime<Backend> = Runtime::new(&BACKEND);
    pub struct Mask;
    impl Drop for Mask {
        fn drop(&mut self) {
            MASK.with(|v| v.set(v.get() - 1));
        }
    }
    unsafe impl NativeServices for Backend {
        type Mask = Mask;
        fn is_owner(&self) -> bool {
            self.owner.get() == Some(&std::thread::current().id())
        }
        fn enter_native(&self) -> Mask {
            MASK.with(|v| v.set(v.get() + 1));
            Mask
        }
        fn with_interaction<R>(&self, f: impl FnOnce(&mut Interaction) -> R) -> R {
            assert!(masked());
            f(&mut self.interaction.lock().unwrap())
        }
        fn fatal(&self) -> ! {
            fatal()
        }
    }
    fn fatal() -> ! {
        if std::env::var("INTERACTION_FATAL_CASE")
            .ok()
            .is_some_and(|s| ["utf8", "bounds", "command", "paste"].contains(&s.as_str()))
        {
            if RELEASES.load(Ordering::Relaxed) != 1
                || masked()
                || BACKEND.interaction.try_lock().is_err()
            {
                std::process::exit(79);
            }
        }
        std::process::exit(77)
    }
    export_browser_interaction!(SLOT, Backend, fatal);
    fn setup() {
        BACKEND.owner.set(std::thread::current().id()).unwrap();
        SLOT.install(&RUNTIME);
    }
    fn empty() -> OwnedText {
        OwnedText {
            data: std::ptr::null(),
            size: 0,
            owner: std::ptr::null_mut(),
            release: None,
        }
    }
    static RELEASES: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn release(p: *mut core::ffi::c_void) {
        assert!(!masked());
        assert!(BACKEND.interaction.try_lock().is_ok());
        unsafe { drop(Box::from_raw(p.cast::<Vec<u8>>())) };
        RELEASES.fetch_add(1, Ordering::Relaxed);
    }
    fn selection(bytes: &[u8]) -> OwnedText {
        let b = Box::new(bytes.to_vec());
        OwnedText {
            data: b.as_ptr(),
            size: b.len(),
            owner: Box::into_raw(b).cast(),
            release: Some(release),
        }
    }
    fn clipboard_command(session: Session, command: u32, text: Option<&[u8]>) -> Result {
        let value = text.map(selection).unwrap_or_else(empty);
        // SAFETY: selection and empty both transfer valid fixture-owned storage.
        unsafe { aluminos_browser_v1_interaction_command(session, command, value) }
    }
    fn key(s: Session, k: u32, label: u32, modifiers: u32) -> Result {
        aluminos_browser_v1_interaction_key(
            s,
            KeyEvent {
                key: k,
                us_label: label,
                pressed: 1,
                modifiers,
            },
        )
    }
    fn read(edits: Edits) -> Vec<(Session, u32, u32, String)> {
        assert!(!masked());
        if edits.count == 0 {
            assert!(edits.owner.is_null() && edits.release.is_none() && edits.edits.is_null());
            return vec![];
        }
        let rows = unsafe { std::slice::from_raw_parts(edits.edits, edits.count) }
            .iter()
            .map(|e| {
                let bytes = if e.text_size == 0 {
                    &[]
                } else {
                    unsafe { std::slice::from_raw_parts(e.text, e.text_size) }
                };
                (
                    e.session,
                    e.action,
                    e.clipboard_command,
                    std::str::from_utf8(bytes).unwrap().to_owned(),
                )
            })
            .collect();
        let before = DROPS.load(Ordering::Relaxed);
        unsafe { edits.release.unwrap()(edits.owner) };
        assert!(DROPS.load(Ordering::Relaxed) > before);
        rows
    }
    fn ok(r: Result) -> Vec<(Session, u32, u32, String)> {
        assert_eq!(r.status, 0);
        read(r.edits)
    }
    fn error(r: Result, status: u32) {
        assert_eq!(r.status, status);
        assert!(read(r.edits).is_empty());
    }
    #[test]
    fn real_exports_and_ownership() {
        setup();
        let f = aluminos_browser_v1_interaction_focus(1, 0);
        assert_eq!((f.status, f.has_session), (0, 1));
        assert!(read(f.cancelled).is_empty());
        let s = f.session;
        assert_eq!(aluminos_browser_v1_interaction_is_current(s), 1);
        assert_eq!(ok(key(s, 1, 'a' as u32, 1))[0].3, "A");
        assert_eq!(ok(key(s, 1, 'a' as u32, 3))[0].3, "a");
        error(key(s, 1, 'A' as u32, 0), 3);
        assert!(
            ok(aluminos_browser_v1_interaction_key(
                s,
                KeyEvent {
                    key: 1,
                    us_label: 'a' as u32,
                    pressed: 0,
                    modifiers: 0
                }
            ))
            .is_empty()
        );
        assert_eq!(ok(key(s, 2, 0, 0))[0].1, 1);
        error(
            clipboard_command(s, 3, None),
            4,
        );
        assert_eq!(ok(key(s, 1, 'e' as u32, 0))[0], (s, 2, 0, "é".into()));
        ok(key(s, 2, 0, 0));
        assert!(
            ok(clipboard_command(s, 1, Some("clipboard 🦀".as_bytes())))
            .is_empty()
        );
        assert_eq!(ok(aluminos_browser_v1_interaction_commit(s))[0].3, "´"); // Copy preserves preedit.
        ok(key(s, 2, 0, 0));
        let paste = ok(clipboard_command(s, 3, None));
        assert_eq!(paste.iter().map(|e| e.1).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(paste[1].3, "clipboard 🦀");
        ok(key(s, 2, 0, 0));
        let cut = ok(clipboard_command(s, 2, Some(b"")));
        assert_eq!(cut.iter().map(|e| e.1).collect::<Vec<_>>(), [3, 6]);
        assert_eq!(
            ok(clipboard_command(s, 3, None))[0].3,
            ""
        );
        assert_eq!(ok(key(s, 1, 'x' as u32, 4))[0].2, 2);
        ok(key(s, 2, 0, 0));
        let f = aluminos_browser_v1_interaction_focus(1, 0);
        assert_ne!(f.session, s);
        assert_eq!(read(f.cancelled)[0], (s, 3, 0, "".into()));
        assert_eq!(aluminos_browser_v1_interaction_is_current(s), 0);
        error(
            clipboard_command(s, 1, Some(b"stale")),
            1,
        );
        assert_eq!(RELEASES.load(Ordering::Relaxed), 3);
        let new = f.session;
        // External system focus invalidation is authoritative, not the bridge cache.
        {
            let _mask = BACKEND.enter_native();
            BACKEND.with_interaction(|i| {
                i.focus(Some(aluminos_interaction::ClientId(900))).unwrap();
            });
        }
        assert_eq!(aluminos_browser_v1_interaction_is_current(new), 0);
        error(aluminos_browser_v1_interaction_commit(new), 1);
        let f = aluminos_browser_v1_interaction_focus(1, 7);
        read(f.cancelled);
        ok(key(f.session, 2, 0, 0));
        assert_eq!(
            ok(aluminos_browser_v1_interaction_cancel(f.session))[0].1,
            3
        );
        assert!(ok(aluminos_browser_v1_interaction_cancel(f.session)).is_empty());
        // Physical Ctrl+Space selects the system engine through the real ABI.
        let s = f.session;
        assert_eq!(ok(key(s, 1, ' ' as u32, 4))[0].1, 3);
        // Repeated/duplicate downs must not toggle back to Latin.
        assert_eq!(ok(key(s, 1, ' ' as u32, 4))[0].1, 3);
        ok(aluminos_browser_v1_interaction_key(s, KeyEvent {
            key: 1, us_label: ' ' as u32, pressed: 0, modifiers: 4,
        }));
        let mut spelling = String::new();
        for c in "nihao".chars() {
            spelling.push(c);
            assert_eq!(ok(key(s, 1, c as u32, 0))[0], (s, 1, 0, spelling.clone()));
        }
        assert_eq!(ok(key(s, 1, ' ' as u32, 0))[0], (s, 2, 0, "你好".into()));
        ok(aluminos_browser_v1_interaction_key(s, KeyEvent {
            key: 1, us_label: ' ' as u32, pressed: 0, modifiers: 0,
        }));
        ok(key(s, 1, 'n' as u32, 0));
        assert_eq!(ok(key(s, 1, ' ' as u32, 4))[0].1, 3); // switch cancels
        ok(aluminos_browser_v1_interaction_key(s, KeyEvent {
            key: 1, us_label: ' ' as u32, pressed: 0, modifiers: 4,
        }));
        assert_eq!(ok(key(s, 1, 'a' as u32, 0))[0], (s, 4, 0, "a".into()));
        let f = aluminos_browser_v1_interaction_focus(0, 0);
        assert_eq!(f.has_session, 0);
        read(f.cancelled);
        // A platform copy can originate in a selection outside an editor.
        // The next editor and the platform reader share the system value.
        extern "C" fn copy_text(_: *mut core::ffi::c_void, out: *mut u8, size: usize) {
            assert!(!masked() && BACKEND.interaction.try_lock().is_ok());
            let bytes = "A你好".as_bytes();
            assert_eq!(size, bytes.len());
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, size) };
        }
        extern "C" fn receive_text(context: *mut core::ffi::c_void, data: *const u8, size: usize) {
            assert!(!masked() && BACKEND.interaction.try_lock().is_ok());
            let output = unsafe { &mut *context.cast::<Vec<u8>>() };
            output.extend_from_slice(unsafe { std::slice::from_raw_parts(data, size) });
        }
        aluminos_browser_v1_clipboard_write("A你好".len(), std::ptr::null_mut(), copy_text);
        let mut output = Vec::<u8>::new();
        aluminos_browser_v1_clipboard_read(std::ptr::from_mut(&mut output).cast(), receive_text);
        assert_eq!(output, "A你好".as_bytes());
        let next = aluminos_browser_v1_interaction_focus(1, 21).session;
        let pasted = ok(clipboard_command(next, 3, None));
        assert_eq!(pasted, vec![(next, 4, 0, "A你好".into())]);
        assert!(ALLOCS.load(Ordering::Relaxed) > 0);
    }
    #[test]
    fn terminal_contracts() {
        if let Ok(case) = std::env::var("INTERACTION_FATAL_CASE") {
            if case == "inactive" {
                aluminos_browser_v1_interaction_focus(0, 0);
                unreachable!()
            }
            setup();
            let s = aluminos_browser_v1_interaction_focus(1, 1).session;
            unsafe extern "C" fn reenter(p: *mut core::ffi::c_void) {
                unsafe { release(p) };
                aluminos_browser_v1_interaction_focus(0, 0);
            }
            match case.as_str() {
                "owner" => {
                    std::thread::spawn(|| aluminos_browser_v1_interaction_focus(0, 0).status)
                        .join()
                        .unwrap();
                }
                "twice" => SLOT.install(&RUNTIME),
                "flags" => {
                    key(s, 1, 97, 32);
                }
                "scalar" => {
                    key(s, 1, 0xd800, 0);
                }
                "focus" => {
                    aluminos_browser_v1_interaction_focus(2, 1);
                }
                "pressed" => {
                    aluminos_browser_v1_interaction_key(
                        s,
                        KeyEvent {
                            key: 1,
                            us_label: 97,
                            pressed: 2,
                            modifiers: 0,
                        },
                    );
                }
                "key" => {
                    key(s, 8, 0, 0);
                }
                "reentry" => {
                    let mut t = selection(b"x");
                    t.release = Some(reenter);
                    unsafe {
                        aluminos_browser_v1_interaction_command(s, 1, t);
                    }
                }
                "utf8" | "bounds" | "command" | "paste" => {
                    let mut t = selection(&[0xff]);
                    if case == "bounds" {
                        t.size = usize::MAX;
                    }
                    unsafe {
                        aluminos_browser_v1_interaction_command(
                            s,
                            if case == "command" {
                                99
                            } else if case == "paste" {
                                3
                            } else {
                                1
                            },
                            t,
                        );
                    }
                }
                _ => unreachable!(),
            }
            panic!("fatal contract returned");
        }
        for case in [
            "inactive", "owner", "twice", "flags", "scalar", "focus", "pressed", "key", "reentry",
            "utf8", "bounds", "command", "paste",
        ] {
            let code = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::terminal_contracts", "--nocapture"])
                .env("INTERACTION_FATAL_CASE", case)
                .status()
                .unwrap()
                .code();
            assert_eq!(code, Some(77), "{case}");
        }
    }
    #[test]
    fn layouts() {
        use std::mem::{align_of as a, offset_of, size_of as s};
        assert_eq!((s::<Session>(), a::<Session>()), (16, 8));
        assert_eq!((s::<OwnedText>(), a::<OwnedText>()), (32, 8));
        assert_eq!((s::<Edit>(), a::<Edit>()), (40, 8));
        assert_eq!((s::<Edits>(), a::<Edits>()), (32, 8));
        assert_eq!((s::<Result>(), a::<Result>()), (40, 8));
        assert_eq!((s::<FocusResult>(), a::<FocusResult>()), (56, 8));
        assert_eq!((s::<KeyEvent>(), a::<KeyEvent>()), (16, 4));
        assert_eq!(offset_of!(Edit, text), 24);
        assert_eq!(offset_of!(Result, edits), 8);
        assert_eq!(offset_of!(FocusResult, cancelled), 24);
    }
}

// Checked both on the native host and freestanding x86 target.
const _: () = {
    use aluminos_browser_interaction::*;
    use core::mem::{align_of, offset_of, size_of};
    assert!(size_of::<Session>() == 16 && align_of::<Session>() == 8);
    assert!(offset_of!(Session, client) == 0);
    assert!(offset_of!(Session, generation) == 8);
    assert!(size_of::<OwnedText>() == 32 && align_of::<OwnedText>() == 8);
    assert!(offset_of!(OwnedText, data) == 0);
    assert!(offset_of!(OwnedText, size) == 8);
    assert!(offset_of!(OwnedText, owner) == 16);
    assert!(offset_of!(OwnedText, release) == 24);
    assert!(size_of::<Edit>() == 40 && align_of::<Edit>() == 8);
    assert!(offset_of!(Edit, session) == 0);
    assert!(offset_of!(Edit, action) == 16);
    assert!(offset_of!(Edit, clipboard_command) == 20);
    assert!(offset_of!(Edit, text) == 24);
    assert!(offset_of!(Edit, text_size) == 32);
    assert!(size_of::<Edits>() == 32 && align_of::<Edits>() == 8);
    assert!(offset_of!(Edits, edits) == 0);
    assert!(offset_of!(Edits, count) == 8);
    assert!(offset_of!(Edits, owner) == 16);
    assert!(offset_of!(Edits, release) == 24);
    assert!(size_of::<Result>() == 40 && align_of::<Result>() == 8);
    assert!(offset_of!(Result, status) == 0);
    assert!(offset_of!(Result, edits) == 8);
    assert!(size_of::<FocusResult>() == 56 && align_of::<FocusResult>() == 8);
    assert!(offset_of!(FocusResult, status) == 0);
    assert!(offset_of!(FocusResult, has_session) == 4);
    assert!(offset_of!(FocusResult, session) == 8);
    assert!(offset_of!(FocusResult, cancelled) == 24);
    assert!(size_of::<KeyEvent>() == 16 && align_of::<KeyEvent>() == 4);
    assert!(offset_of!(KeyEvent, key) == 0);
    assert!(offset_of!(KeyEvent, us_label) == 4);
    assert!(offset_of!(KeyEvent, pressed) == 8);
    assert!(offset_of!(KeyEvent, modifiers) == 12);
};
