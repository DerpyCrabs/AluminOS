use crate::derpl_ffi::window_desktop as wd;
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::mem::size_of;

pub use wd::{Point as WinPoint, Rect as WinRect};

/// A counted buffer can end in a partial code unit (LocalSize includes padding).
pub fn read_utf16_bytes(address: u64, bytes: usize, read: impl FnOnce(u64, &mut [u8]) -> bool) -> Option<Vec<u16>> {
    let n = bytes / 2;
    if n == 0 { return Some(Vec::new()); }
    if address < 65536 || n > 32 * 1024 * 1024 { return None; }
    address.checked_add((2 * n) as u64)?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(2 * n).ok()?;
    raw.resize(2 * n, 0);
    if !read(address, &mut raw) { return None; }
    Some(raw.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect())
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WinMsg {
    pub hwnd: u64,
    pub message: u32,
    pub _pad0: u32,
    pub wparam: u64,
    pub lparam: u64,
    pub time: u32,
    pub pt: WinPoint,
    pub _pad1: u32,
}
const _: () = assert!(size_of::<WinMsg>() == 48);

pub const DESKTOP_WINDOW: u64 = 0x7fff_0000_0001;
pub const WM_CREATE: u32 = 0x0001;
pub const WM_DESTROY: u32 = 0x0002;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub use crate::gdi::WM_PAINT;
pub const WM_SHOWWINDOW: u32 = 0x0018;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_ACTIVATEAPP: u32 = 0x001C;
pub const WM_NCCREATE: u32 = 0x0081;
pub const WM_NCCALCSIZE: u32 = 0x0083;
pub const WM_NCHITTEST: u32 = 0x0084;
pub const WM_NCLBUTTONDOWN: u32 = 0x00A1;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_SYSCOMMAND: u32 = 0x0112;
pub const HTCLIENT: i64 = 1;
pub const HTCAPTION: i64 = 2;
pub const SC_MOVE: u64 = 0xF010;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_MOUSEHWHEEL: u32 = 0x020E;
pub const WM_POINTERUPDATE: u32 = 0x0245;
pub const WM_POINTERDOWN: u32 = 0x0246;
pub const WM_POINTERUP: u32 = 0x0247;
pub const PT_MOUSE: u32 = 4;
pub const POINTER_ID_MOUSE: u32 = 1;
pub const POINTER_MESSAGE_FLAG_INRANGE: u64 = 0x0002;
pub const POINTER_MESSAGE_FLAG_INCONTACT: u64 = 0x0004;
pub const POINTER_MESSAGE_FLAG_FIRSTBUTTON: u64 = 0x0010;
pub const POINTER_MESSAGE_FLAG_SECONDBUTTON: u64 = 0x0020;
pub const POINTER_MESSAGE_FLAG_THIRDBUTTON: u64 = 0x0040;
pub const POINTER_MESSAGE_FLAG_FOURTHBUTTON: u64 = 0x0080;
pub const POINTER_MESSAGE_FLAG_FIFTHBUTTON: u64 = 0x0100;
pub const POINTER_MESSAGE_FLAG_PRIMARY: u64 = 0x2000;
pub const WM_INPUT_DEVICE_CHANGE: u32 = 0x00fe;
pub const WM_INPUT: u32 = 0x00ff;
pub const PM_NOREMOVE: u32 = 0;
pub const PM_REMOVE: u32 = 1;

pub const RID_INPUT: u32 = 0x1000_0003;
pub const RID_HEADER: u32 = 0x1000_0005;
pub const RIM_TYPEMOUSE: u32 = 0;
pub const RIM_TYPEKEYBOARD: u32 = 1;
pub const RIDEV_REMOVE: u32 = 0x0000_0001;
pub const RIDEV_DEVNOTIFY: u32 = 0x0000_2000;
pub const GIDC_ARRIVAL: u64 = 1;
pub const RI_MOUSE_LEFT_BUTTON_DOWN: u16 = 0x0001;
pub const RI_MOUSE_LEFT_BUTTON_UP: u16 = 0x0002;
pub const RI_MOUSE_RIGHT_BUTTON_DOWN: u16 = 0x0004;
pub const RI_MOUSE_RIGHT_BUTTON_UP: u16 = 0x0008;
pub const RI_MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
pub const RI_MOUSE_MIDDLE_BUTTON_UP: u16 = 0x0020;
pub const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
pub const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
pub const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
pub const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;
pub const RI_MOUSE_WHEEL: u16 = 0x0400;
pub const RI_MOUSE_HWHEEL: u16 = 0x0800;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawInputPacket {
    Mouse { dx: i32, dy: i32, button_flags: u16, button_data: u16 },
    Keyboard { make_code: u16, flags: u16, vkey: u16, message: u32 },
}

impl From<WinMsg> for wd::Msg {
    fn from(m: WinMsg) -> Self {
        Self {
            hwnd: m.hwnd,
            code: m.message,
            pad: m._pad0,
            wparam: m.wparam,
            lparam: m.lparam,
            time: m.time,
            pt: m.pt,
            reserved: m._pad1,
        }
    }
}

impl From<wd::Msg> for WinMsg {
    fn from(m: wd::Msg) -> Self {
        Self {
            hwnd: m.hwnd,
            message: m.code,
            _pad0: m.pad,
            wparam: m.wparam,
            lparam: m.lparam,
            time: m.time,
            pt: m.pt,
            _pad1: m.reserved,
        }
    }
}

impl From<RawInputPacket> for wd::Packet {
    fn from(packet: RawInputPacket) -> Self {
        match packet {
            RawInputPacket::Mouse { dx, dy, button_flags, button_data } => {
                Self { dx, dy, flags: button_flags, data: button_data, ..Self::default() }
            }
            RawInputPacket::Keyboard { make_code, flags, vkey, message } => {
                Self { keyboard: true, make: make_code, flags, vk: vkey, code: message, ..Self::default() }
            }
        }
    }
}

impl From<wd::Packet> for RawInputPacket {
    fn from(p: wd::Packet) -> Self {
        if p.keyboard {
            Self::Keyboard { make_code: p.make, flags: p.flags, vkey: p.vk, message: p.code }
        } else {
            Self::Mouse { dx: p.dx, dy: p.dy, button_flags: p.flags, button_data: p.data }
        }
    }
}

impl RawInputPacket {
    pub fn encode(self, header_only: bool) -> ([u8; 48], usize) {
        let mut bytes = [0; 48];
        let n = wd::wwd_encode_packet(self.into(), header_only, &mut bytes);
        (bytes, n)
    }
}

pub fn hid_scancode_to_win32(hid: u32) -> (u8, u8, bool) {
    let k = wd::wwd_hid(hid);
    (k.vk, k.scan, k.extended)
}

pub fn key_lparam(scancode: u8, extended: bool, down: bool, was_down: bool) -> u64 {
    wd::wwd_key_lparam(scancode, extended, down, was_down)
}

pub fn vk_to_unicode_char(vk: u8, shift: bool, caps: bool) -> Option<u16> {
    let ch = wd::wwd_vk_char(vk, shift, caps);
    (ch != 0).then_some(ch)
}

pub struct WindowClass {
    pub pid: u32,
    pub atom: u16,
    pub name: String,
    pub wnd_proc: u64,
    pub instance: u64,
    pub style: u32,
}
pub struct WindowState {
    pub owner_pid: u32,
    pub class_atom: u16,
    pub parent: u64,
    pub has_menu: bool,
    pub hwnd: u64,
    pub native_id: u64,
    pub class_name: String,
    pub wnd_proc: u64,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub style: u32,
    pub ex_style: u32,
    pub user_data: u64,
    pub owner_tid: u64,
    pub dpi_context: i32,
    pub client_decorated: bool,
    pub dwm_extended: bool,
    pub nc_probed: bool,
    pub nc_frame: Option<WinRect>,
}
pub enum ClassId<'a> {
    Name(&'a str),
    Atom(u16),
}
impl<'a> From<&'a str> for ClassId<'a> {
    fn from(name: &'a str) -> Self {
        Self::Name(name)
    }
}
impl From<u16> for ClassId<'_> {
    fn from(atom: u16) -> Self {
        Self::Atom(atom)
    }
}

impl<'a> ClassId<'a> {
    fn parts(self) -> (u16, &'a [u8]) {
        match self {
            Self::Name(s) => (0, s.as_bytes()),
            Self::Atom(a) => (a, &[]),
        }
    }
}

impl WinRect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let area = wd::wwd_intersect_rect(self, other);
        (!wd::wwd_empty_rect(area)).then_some(area)
    }
}

// Borrowed class and window records must stay at stable addresses until the next mutable borrow.
pub struct WindowManager {
    id: u64,
    classes: BTreeMap<u16, WindowClass>,
    windows: BTreeMap<u64, WindowState>,
    borrowed: core::sync::atomic::AtomicU64,
    pub raw_mouse_enabled: bool,
    pub raw_keyboard_enabled: bool,
    pub raw_mouse_target: u64,
    pub raw_keyboard_target: u64,
    pub foreground_hwnd: u64,
    pub focus_hwnd: u64,
    pub capture_hwnd: u64,
    pub cursor_pos: WinPoint,
    pub relative_mouse: bool,
    pub key_states: [u8; 256],
}
impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowManager {
    fn drop(&mut self) {
        if self.id != 0 {
            wd::wwd_manager_drop(self.id);
        }
    }
}

fn handle(h: u64) -> Option<u64> {
    (h != 0).then_some(h)
}

fn default_thread(pid: u32) -> u64 {
    u64::MAX - u64::from(pid)
}

impl WindowManager {
    pub fn new() -> Self {
        let id = wd::wwd_manager_new();
        assert_ne!(id, 0, "window manager allocation failed");
        Self::with_id(id)
    }

    pub fn shared() -> Self {
        Self::with_id(0)
    }

    fn with_id(id: u64) -> Self {
        Self {
            id,
            classes: BTreeMap::new(),
            windows: BTreeMap::new(),
            borrowed: core::sync::atomic::AtomicU64::new(0),
            raw_mouse_enabled: false,
            raw_keyboard_enabled: false,
            raw_mouse_target: 0,
            raw_keyboard_target: 0,
            foreground_hwnd: 0,
            focus_hwnd: 0,
            capture_hwnd: 0,
            cursor_pos: WinPoint::default(),
            relative_mouse: false,
            key_states: [0; 256],
        }
    }

    // get_mut lends an ordinary &mut WindowState. Publish its final contents on reentry.
    fn sync(&self) -> bool {
        use core::sync::atomic::Ordering;
        let h = self.borrowed.load(Ordering::Acquire);
        if h == 0 {
            return true;
        }
        let Some(w) = self.windows.get(&h) else { return true };
        if !wd::wwd_manager_sync(self.id, w.info(), w.title.as_bytes()) {
            return false;
        }
        self.borrowed.store(0, Ordering::Release);
        true
    }

    pub fn register_class(&mut self, pid: u32, name: &str, wnd_proc: u64, instance: u64, style: u32) -> u16 {
        let info = wd::ClassInfo { atom: 0, wnd_proc, instance, style };
        let atom = wd::wwd_manager_register(self.id, pid, name.as_bytes(), info);
        if atom != 0 {
            self.classes.insert(atom, WindowClass { pid, atom, name: name.into(), wnd_proc, instance, style });
        }
        atom
    }

    pub fn class_by_name(&self, pid: u32, name: &str) -> Option<&WindowClass> {
        self.get_class(pid, name)
    }
    pub fn class_by_atom(&self, pid: u32, atom: u16) -> Option<&WindowClass> {
        self.get_class(pid, atom)
    }
    pub fn get_class<'a>(&self, pid: u32, class: impl Into<ClassId<'a>>) -> Option<&WindowClass> {
        let (atom, name) = class.into().parts();
        self.classes.get(&wd::wwd_manager_class(self.id, pid, atom, name))
    }
    pub fn unregister_class<'a>(&mut self, pid: u32, class: impl Into<ClassId<'a>>) -> Result<(), u32> {
        let (atom, name) = class.into().parts();
        let key = wd::wwd_manager_class(self.id, pid, atom, name);
        let error = wd::wwd_manager_unregister(self.id, pid, atom, name);
        if error != 0 {
            return Err(error);
        }
        self.classes.remove(&key);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_window<'a>(
        &mut self,
        pid: u32,
        class: impl Into<ClassId<'a>>,
        title: &str,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        style: u32,
        ex_style: u32,
        native_id: u64,
    ) -> Option<u64> {
        self.create(0, pid, class.into(), title, x, y, width, height, style, ex_style, native_id)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn create_window_with_hwnd<'a>(
        &mut self,
        hwnd: u64,
        pid: u32,
        class: impl Into<ClassId<'a>>,
        title: &str,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        style: u32,
        ex_style: u32,
        native_id: u64,
    ) -> Option<u64> {
        handle(hwnd)?;
        self.create(hwnd, pid, class.into(), title, x, y, width, height, style, ex_style, native_id)
    }
    #[allow(clippy::too_many_arguments)]
    fn create(
        &mut self,
        requested: u64,
        pid: u32,
        class: ClassId<'_>,
        title: &str,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        style: u32,
        ex_style: u32,
        native_id: u64,
    ) -> Option<u64> {
        self.sync();
        let (atom, name) = class.parts();
        let c = wd::Create {
            pid,
            tid: default_thread(pid),
            atom,
            style,
            ex: ex_style,
            native: native_id,
            bounds: wd::Bounds { x, y, width: width.try_into().ok()?, height: height.try_into().ok()? },
            ..Default::default()
        };
        let info = wd::wwd_manager_create(self.id, requested, c, name, title.as_bytes());
        let hwnd = handle(info.hwnd)?;
        let len = wd::wwd_manager_name(self.id, hwnd, &mut []);
        let mut bytes = alloc::vec![0; len + 1];
        let n = wd::wwd_manager_name(self.id, hwnd, &mut bytes);
        bytes.truncate(n);
        self.windows.insert(
            hwnd,
            WindowState {
                owner_pid: pid,
                class_atom: info.atom,
                parent: 0,
                has_menu: false,
                hwnd,
                native_id,
                class_name: String::from_utf8(bytes).ok()?,
                wnd_proc: info.wnd_proc,
                title: title.into(),
                x,
                y,
                width,
                height,
                style,
                ex_style,
                user_data: 0,
                owner_tid: 0,
                dpi_context: info.dpi,
                client_decorated: info.decorated,
                dwm_extended: false,
                nc_probed: false,
                nc_frame: None,
            },
        );
        Some(hwnd)
    }

    pub fn raise_window(&mut self, hwnd: u64) {
        self.set_z_order(hwnd, 0);
    }
    pub fn set_z_order(&mut self, hwnd: u64, insert_after: u64) {
        self.sync();
        wd::wwd_manager_reorder(self.id, hwnd, insert_after);
    }
    pub fn get(&self, hwnd: u64) -> Option<&WindowState> {
        self.windows.get(&hwnd)
    }
    pub fn get_mut(&mut self, hwnd: u64) -> Option<&mut WindowState> {
        self.sync();
        *self.borrowed.get_mut() = hwnd;
        self.windows.get_mut(&hwnd)
    }
    pub fn native_id(&self, hwnd: u64) -> Option<u64> {
        Some(self.get(hwnd)?.native_id)
    }

    fn input(&self) -> wd::Input {
        wd::Input { foreground: self.foreground_hwnd, focus: self.focus_hwnd, capture: self.capture_hwnd }
    }
    pub fn set_capture(&mut self, hwnd: u64) -> u64 {
        self.sync();
        let mut input = self.input();
        let old = wd::wwd_manager_capture(self.id, hwnd, &mut input);
        self.capture_hwnd = input.capture;
        old
    }

    pub fn is_child(&self, parent: u64, hwnd: u64) -> bool {
        self.sync() && wd::wwd_manager_child(self.id, parent, hwnd)
    }
    pub fn ancestor(&self, hwnd: u64, flags: u32) -> Option<u64> {
        if !self.sync() {
            return None;
        }
        handle(wd::wwd_manager_ancestor(self.id, hwnd, flags))
    }
    pub fn presentation_id(&self, hwnd: u64) -> Option<u64> {
        if !self.sync() {
            return None;
        }
        handle(wd::wwd_manager_presenter(self.id, hwnd))
    }
    pub fn subsurface_layout(&self, hwnd: u64) -> Option<(u64, WinRect, (u32, u32), bool)> {
        if !self.sync() {
            return None;
        }
        let l = wd::wwd_manager_layout(self.id, hwnd);
        Some((handle(l.root)?, l.area, (l.width as u32, l.height as u32), l.visible))
    }
    pub fn keyboard_target(&self, root: u64) -> u64 {
        self.sync();
        wd::wwd_manager_keyboard_target(self.id, root, self.focus_hwnd)
    }
    pub fn pointer_target(&self, root: u64, pt: WinPoint) -> (u64, WinPoint) {
        self.sync();
        let mut local = WinPoint::default();
        let h = wd::wwd_manager_pointer_target(self.id, root, self.capture_hwnd, pt, &mut local);
        (h, local)
    }
    pub fn window_from_point(&self, pt: WinPoint) -> Option<u64> {
        self.sync();
        handle(wd::wwd_manager_hit(self.id, self.foreground_hwnd, pt))
    }
    pub fn all(&self) -> impl Iterator<Item = &WindowState> {
        self.windows.values()
    }
    pub fn hwnd_for_native(&self, native_id: u64) -> Option<u64> {
        self.sync();
        handle(wd::wwd_manager_reverse(self.id, native_id))
    }
    fn handles(&self, pid: u32, tid: u64, parent: u64) -> Vec<u64> {
        self.sync();
        let n = wd::wwd_manager_list(self.id, pid, tid, parent, &mut []);
        let mut bytes = alloc::vec![0; n * 8];
        let count = wd::wwd_manager_list(self.id, pid, tid, parent, &mut bytes);
        bytes.chunks_exact(8).take(count).map(|v| u64::from_le_bytes(v.try_into().unwrap())).collect()
    }
    pub fn descendants(&self, ancestor: u64) -> Vec<u64> {
        self.handles(0, 0, ancestor)
    }
    pub fn clear_hidden_input_targets(&mut self, hwnd: u64) {
        self.sync();
        let input = wd::wwd_manager_clear_input(self.id, hwnd, self.input());
        self.foreground_hwnd = input.foreground;
        self.focus_hwnd = input.focus;
        self.capture_hwnd = input.capture;
    }
    fn retire(&mut self, hwnd: u64) {
        self.sync();
        wd::wwd_manager_retire(self.id, hwnd, 0, 0);
        loop {
            let release = wd::wwd_manager_release(self.id);
            let h = release.hwnd;
            if h == 0 {
                break;
            }
            self.windows.remove(&h);
            if self.foreground_hwnd == h {
                self.foreground_hwnd = 0;
            }
            if self.focus_hwnd == h {
                self.focus_hwnd = 0;
            }
            if self.capture_hwnd == h {
                self.capture_hwnd = 0;
            }
        }
    }
    pub fn destroy_window(&mut self, hwnd: u64) -> Option<u64> {
        let native = self.native_id(hwnd)?;
        self.retire(hwnd);
        Some(native)
    }
    pub fn set_owner_tid(&mut self, hwnd: u64, tid: u64) {
        if let Some(w) = self.get_mut(hwnd) {
            w.owner_tid = tid;
            self.sync();
        }
    }
    pub fn ensure_queue(&mut self, tid: u64) {
        wd::wwd_manager_queue(self.id, tid);
    }
    pub fn retire_queue(&mut self, tid: u64) {
        self.sync();
        wd::wwd_manager_retire(self.id, 0, 0, tid);
    }
    pub fn thread_windows(&self, tid: u64) -> Vec<u64> {
        self.handles(0, tid, 0)
    }

    pub fn process_windows(&self, pid: u32) -> Vec<u64> {
        self.handles(pid, 0, 0)
    }

    pub fn retire_process_classes(&mut self, pid: u32) {
        wd::wwd_manager_retire(self.id, 0, pid, 0);
        self.classes.retain(|_, c| c.pid != pid);
    }
    pub fn post_thread(&mut self, tid: u64, message: u32, wparam: u64, lparam: u64) -> Result<(), u32> {
        let m = wd::Msg { code: message, wparam, lparam, ..Default::default() };
        match wd::wwd_manager_post(self.id, tid, m, true) {
            0 => Ok(()),
            error => Err(error),
        }
    }
    pub fn post_message(&mut self, msg: WinMsg) {
        let tid = self.get(msg.hwnd).map_or(0, |w| w.owner_tid);
        self.post_message_for_thread(tid, msg);
    }
    pub fn post_message_for_thread(&mut self, target_tid: u64, msg: WinMsg) {
        self.sync();
        wd::wwd_manager_post(self.id, target_tid, msg.into(), false);
    }
    pub fn post_quit(&mut self, code: i32) {
        self.post_quit_for_thread(0, code);
    }
    pub fn post_quit_for_thread(&mut self, target_tid: u64, code: i32) {
        self.post_message_for_thread(
            target_tid,
            WinMsg { message: WM_QUIT, wparam: code as u64, ..Default::default() },
        );
    }

    pub fn invalidate_rect(&mut self, hwnd: u64, rect: Option<WinRect>, erase: bool) -> bool {
        self.sync() && wd::wwd_manager_paint(self.id, hwnd, rect.unwrap_or_default(), rect.is_none(), true, erase)
    }
    pub fn validate_rect(&mut self, hwnd: u64, rect: Option<WinRect>) -> bool {
        wd::wwd_manager_paint(self.id, hwnd, rect.unwrap_or_default(), rect.is_none(), false, false)
    }
    fn damage(&self, hwnd: u64, take: bool) -> Option<(WinRect, bool)> {
        let d = wd::wwd_manager_damage(self.id, hwnd, take);
        (d.area != WinRect::default()).then_some((d.area, d.erase))
    }
    pub fn update_rect(&self, hwnd: u64) -> Option<(WinRect, bool)> {
        self.damage(hwnd, false)
    }
    pub fn take_update(&mut self, hwnd: u64) -> Option<(WinRect, bool)> {
        self.damage(hwnd, true)
    }
    pub fn paint_status(&mut self, tid: u64) -> (bool, bool) {
        self.sync();
        let bits = wd::wwd_manager_paint_status(self.id, tid, true);
        (bits >> 16 != 0, bits & 32 != 0)
    }
    pub fn is_message_queue_empty(&self) -> bool {
        self.sync();
        !self.has_messages_for_thread(0) && wd::wwd_manager_paint_status(self.id, 0, false) == 0
    }
    pub fn has_messages_for_thread(&self, caller_tid: u64) -> bool {
        wd::wwd_manager_pending(self.id, caller_tid)
    }
    pub fn peek_message(&mut self, hwnd_filter: u64, min: u32, max: u32, remove: u32) -> Option<WinMsg> {
        self.peek_message_for_thread(0, hwnd_filter, min, max, remove)
    }
    pub fn peek_message_for_thread(
        &mut self,
        caller_tid: u64,
        hwnd_filter: u64,
        min: u32,
        max: u32,
        remove: u32,
    ) -> Option<WinMsg> {
        self.sync();
        let f = wd::Filter { hwnd: hwnd_filter, low: min, high: max, flags: remove };
        let mut m = wd::Msg::default();
        wd::wwd_manager_peek(self.id, caller_tid, f, self.cursor_pos, &mut m).then(|| m.into())
    }
    pub fn set_key(&mut self, vk: u8, down: bool) {
        self.key_states = wd::wwd_manager_set_key(self.id, vk, down).values;
    }
    pub fn is_key_down(&self, vk: u8) -> bool {
        wd::wwd_manager_key(self.id, vk) & 128 != 0
    }
    pub fn is_key_toggled(&self, vk: u8) -> bool {
        wd::wwd_manager_key(self.id, vk) & 1 != 0
    }
    pub fn mouse_wparam_modifiers(&self) -> u64 {
        wd::wwd_manager_modifiers(self.id)
    }
    pub fn push_raw_input(&mut self, pkt: RawInputPacket) -> u64 {
        wd::wwd_manager_push_raw(self.id, pkt.into())
    }
    pub fn get_raw_input(&self, handle: u64) -> Option<RawInputPacket> {
        let mut p = wd::Packet::default();
        wd::wwd_manager_raw(self.id, handle, &mut p).then(|| p.into())
    }
    pub fn push_raw_mouse_delta(&mut self, dx: i32, dy: i32) {
        wd::wwd_manager_delta(self.id, WinPoint { x: dx, y: dy }, false);
    }
    pub fn take_raw_mouse_delta(&mut self) -> (i32, i32) {
        let d = wd::wwd_manager_delta(self.id, WinPoint::default(), true);
        (d.x, d.y)
    }
}

fn size((width, height): (u32, u32)) -> wd::Size {
    wd::Size { width, height }
}

pub fn display_mode_for_index(native: (u32, u32), active: (u32, u32), mode_num: u32) -> Option<(u32, u32)> {
    let mode = wd::wwd_mode_for(size(native), size(active), mode_num);
    (mode.width != 0 || mode_num == u32::MAX || mode_num == u32::MAX - 1 || mode_num == 0)
        .then_some((mode.width, mode.height))
}

#[cfg(test)]
mod thread_queue_tests {
    use super::*;

    #[test]
    fn per_thread_message_queue_isolates_window_owners() {
        let mut wm = WindowManager::new();
        assert_ne!(wm.register_class(1, "MsgWnd", 0x1000, 0, 0), 0);
        let hwnd1 = wm.create_window(1, "MsgWnd", "", 0, 0, 10, 10, 0, 0, 0).unwrap();
        wm.set_owner_tid(hwnd1, 101);
        wm.post_message(WinMsg { hwnd: hwnd1, message: 0xC001, ..WinMsg::default() });
        // Worker thread 202 must not steal thread 101's window message.
        assert!(!wm.has_messages_for_thread(202));
        assert!(wm.peek_message_for_thread(202, 0, 0, 0, PM_REMOVE).is_none());
        // Owner thread 101 receives its message.
        assert!(wm.has_messages_for_thread(101));
        let m = wm.peek_message_for_thread(101, 0, 0, 0, PM_REMOVE).unwrap();
        assert_eq!(m.hwnd, hwnd1);
        assert_eq!(m.message, 0xC001);
        assert!(wm.is_message_queue_empty());
    }
}

/// Two user objects exposed by the interactive desktop. The session has
/// one local identity, also returned by GetTokenInformation(TokenUser).
pub const WINDOW_STATION: u64 = 0x10;
pub const INPUT_DESKTOP: u64 = 0x5100_0001;
pub const SESSION_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 0xe9, 3, 0, 0];

/// Self-relative SECURITY_DESCRIPTOR with an owner-only access list.
/// Only owner, primary group and DACL queries are supported. No auditing
/// privileges or additional desktops are exposed by this session.
pub fn user_object_descriptor(handle: u64, fields: u32) -> Result<Vec<u8>, u32> {
    let mut bytes = alloc::vec![0; 72];
    let mut n = 0;
    let error = wd::safe::wwd_user_object_descriptor(handle, fields, &mut bytes, &mut n);
    if error != 0 {
        return Err(error);
    }
    bytes.truncate(n);
    Ok(bytes)
}

pub fn owner_acl(rights: u32) -> Vec<u8> {
    let mut acl = alloc::vec![0; 28];
    wd::wwd_acl(rights, &mut acl);
    acl
}

pub fn object_descriptor(acl: &[u8], fields: u32) -> Result<Vec<u8>, u32> {
    let mut sd = alloc::vec![0; 44 + if fields & 4 != 0 { acl.len() } else { 0 }];
    match wd::wwd_descriptor(acl, fields, &mut sd) {
        0 => Ok(sd),
        error => Err(error),
    }
}

#[test]
fn desktop_descriptor_returns_only_requested_fields_and_an_explicit_principal() {
    for h in [WINDOW_STATION, INPUT_DESKTOP] {
        let sd = user_object_descriptor(h, 7).unwrap();
        assert_eq!(&sd[..4], &[1, 0, 4, 128]);
        assert_eq!(&sd[20..32], &SESSION_SID);
        assert_eq!(&sd[32..44], &SESSION_SID);
        assert_eq!(sd[16], 44);
        assert_eq!(sd[48], 1);
        assert_eq!(&sd[60..], &SESSION_SID);
        let owner = user_object_descriptor(h, 1).unwrap();
        assert_eq!((owner[2], owner[8], owner[16]), (0, 0, 0));
        assert_eq!(user_object_descriptor(h, 0x17), Ok(sd));
        assert_eq!(user_object_descriptor(h, 8), Err(50));
    }
    assert_eq!(user_object_descriptor(0, 4), Err(6));
}

pub fn metric(index: i32, dpi: u32, screen: (u32, u32)) -> i32 {
    wd::wwd_metric(index, dpi, size(screen))
}
pub fn adjust_rect(mut r: WinRect, style: u32, menu: bool, ex: u32, dpi: u32) -> Option<WinRect> {
    wd::wwd_adjust_rect(&mut r, style, menu, ex, dpi).then_some(r)
}

impl WindowManager {
    pub fn top_level(&self) -> impl Iterator<Item = u64> + '_ {
        core::iter::successors(self.find(0, 0, None, None, None), |&h| self.find(0, h, None, None, None))
    }
    pub fn find(
        &self,
        parent: u64,
        after: u64,
        atom: Option<u16>,
        class: Option<&str>,
        title: Option<&str>,
    ) -> Option<u64> {
        self.sync();
        handle(wd::wwd_manager_find(
            self.id,
            parent,
            after,
            atom.unwrap_or(0),
            class.unwrap_or_default().as_bytes(),
            title.unwrap_or_default().as_bytes(),
            title.is_some(),
        ))
    }
    pub fn is_visible(&self, hwnd: u64) -> bool {
        self.sync() && wd::wwd_manager_visible(self.id, hwnd)
    }
    pub fn screen_rect(&self, hwnd: u64) -> Option<WinRect> {
        let mut r = WinRect::default();
        (self.sync() && wd::wwd_manager_screen(self.id, hwnd, &mut r)).then_some(r)
    }
    pub fn pointer_position(&self, hwnd: u64, x: i32, y: i32) -> WinPoint {
        let origin = self.translation(hwnd, 0).unwrap_or_default();
        WinPoint { x: origin.x.saturating_add(x), y: origin.y.saturating_add(y) }
    }

    pub fn translation(&self, from: u64, to: u64) -> Option<WinPoint> {
        let mut pt = WinPoint::default();
        (self.sync() && wd::wwd_manager_translation(self.id, from, to, &mut pt)).then_some(pt)
    }
}

impl WindowState {
    fn info(&self) -> wd::Info {
        wd::Info {
            hwnd: self.hwnd,
            pid: self.owner_pid,
            atom: self.class_atom,
            tid: if self.owner_tid == 0 { default_thread(self.owner_pid) } else { self.owner_tid },
            parent: self.parent,
            menu: u64::from(self.has_menu),
            native: self.native_id,
            wnd_proc: self.wnd_proc,
            user_data: self.user_data,
            style: self.style,
            ex: self.ex_style,
            dpi: self.dpi_context,
            bounds: wd::Bounds { x: self.x, y: self.y, width: self.width as i32, height: self.height as i32 },
            decorated: self.client_decorated,
            extended: self.dwm_extended,
            probed: self.nc_probed,
            inset: self.nc_frame.unwrap_or_default(),
            ..Default::default()
        }
    }
    pub fn visible(&self) -> bool {
        wd::wwd_visible_style(self.style)
    }

    pub fn set_visible(&mut self, visible: bool) -> bool {
        let old = self.visible();
        self.style = wd::wwd_show_style(self.style, visible);
        old
    }

    pub fn borderless_fullscreen(&self, output: (u32, u32)) -> bool {
        wd::wwd_info_fullscreen(self.info(), size(output))
    }
    pub fn uses_client_decorations(&self) -> bool {
        wd::wwd_info_csd(self.info())
    }
    pub fn default_frame(&self, dpi: u32) -> WinRect {
        adjust_rect(WinRect::default(), self.style, self.has_menu, self.ex_style, dpi).unwrap()
    }

    pub fn apply_nc_calcsize(&mut self, proposed: WinRect, returned: WinRect) {
        let frame = wd::wwd_nc_insets(proposed, returned);
        self.nc_frame = Some(frame);
        self.nc_probed = true;
        self.client_decorated = frame.top == 0;
    }
    pub fn client_rect(&self) -> WinRect {
        wd::wwd_info_client(self.info())
    }
}

#[test]
fn nested_window_coordinates_agree_with_dpi_and_nonclient_insets() {
    let mut wm = WindowManager::new();
    let client = WinRect { left: 0, top: 0, right: 200, bottom: 120 };
    let style = 0xc40000;
    let r = adjust_rect(client, style, true, 0, 96).unwrap();
    let parent = wm
        .create_window(
            1,
            "#32770",
            "dialog",
            -20,
            45,
            (r.right - r.left) as u32,
            (r.bottom - r.top) as u32,
            style,
            0,
            0,
        )
        .unwrap();
    wm.get_mut(parent).unwrap().has_menu = true;
    assert_eq!(wm.get(parent).unwrap().client_rect(), client);
    assert!(!wm.get(parent).unwrap().uses_client_decorations());
    let child = wm.create_window(1, "EDIT", "", 4, 5, 80, 14, 0x40000000, 0, 0).unwrap();
    wm.get_mut(child).unwrap().parent = parent;
    assert_eq!(wm.find(0, 0, Some(1234), None, None), None);
    assert_eq!(wm.find(0, 0, None, Some("#32770"), Some("DIALOG")), Some(parent));
    assert_eq!(wm.find(parent, 0, None, Some("Edit"), None), Some(child));
    assert_eq!(wm.find(parent, child, None, None, None), None);
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [parent]);
    assert_eq!(wm.translation(child, parent), Some(WinPoint { x: 4, y: 5 }));
    let screen = wm.screen_rect(child).unwrap();
    assert_eq!(screen.left, -20 - r.left + 4);
    assert_eq!(screen.top, 45 - r.top + 5);
    assert_eq!(wm.pointer_position(child, 5, 6), WinPoint { x: screen.left + 5, y: screen.top + 6 });
    assert_eq!(wm.translation(0, child), Some(WinPoint { x: -screen.left, y: -screen.top }));
    assert_eq!(adjust_rect(client, style, true, 0, 192).unwrap().top, r.top * 2);
    assert_eq!(adjust_rect(client, 0x80000000, false, 0, 144), Some(client));
    wm.get_mut(child).unwrap().parent = child;
    assert!(wm.screen_rect(child).is_none());
}

#[test]
fn client_decorated_and_nc_calcsize_detection() {
    let mut wm = WindowManager::new();
    let style = 0x00CF_0000;
    let outer = adjust_rect(WinRect { left: 0, top: 0, right: 1280, bottom: 720 }, style, false, 0, 96).unwrap();
    let ow = (outer.right - outer.left) as u32;
    let oh = (outer.bottom - outer.top) as u32;
    let proposed = WinRect { left: 100, top: 100, right: 100 + ow as i32, bottom: 100 + oh as i32 };
    let ssd = wm.create_window(1, "#32770", "game", 100, 100, ow, oh, style, 0, 1).unwrap();
    let frame = wm.get(ssd).unwrap().default_frame(96);
    let def_returned = WinRect {
        left: proposed.left - frame.left,
        top: proposed.top - frame.top,
        right: proposed.right - frame.right,
        bottom: proposed.bottom - frame.bottom,
    };
    wm.get_mut(ssd).unwrap().apply_nc_calcsize(proposed, def_returned);
    assert!(!wm.get(ssd).unwrap().uses_client_decorations());
    assert_eq!(wm.get(ssd).unwrap().client_rect(), WinRect { left: 0, top: 0, right: 1280, bottom: 720 });
    // CSD window (e.g. Steam/CEF) returns unchanged rgrc[0] from WM_NCCALCSIZE -> zero top inset.
    let csd_rect = WinRect { left: 200, top: 150, right: 900, bottom: 590 };
    let csd = wm.create_window(1, "#32770", "steam", 200, 150, 700, 440, 0x86CA_0000, 0, 2).unwrap();
    wm.get_mut(csd).unwrap().apply_nc_calcsize(csd_rect, csd_rect);
    assert!(wm.get(csd).unwrap().uses_client_decorations());
    assert_eq!(wm.get(csd).unwrap().client_rect(), WinRect { left: 0, top: 0, right: 700, bottom: 440 });
    // Borderless popup without WS_CAPTION is CSD immediately.
    let borderless = wm.create_window(1, "#32770", "splash", 0, 0, 640, 360, 0x8000_0000, 0, 3).unwrap();
    assert!(wm.get(borderless).unwrap().uses_client_decorations());
    assert_eq!(wm.get(borderless).unwrap().client_rect(), WinRect { left: 0, top: 0, right: 640, bottom: 360 });
}

#[test]
fn visibility_tracks_style_parentage_and_fullscreen_bounds() {
    let mut m = WindowManager::new();
    let popup = m.create_window(1, "#32770", "popup", 0, 0, 800, 600, 0x8000_0000, 0, 1).unwrap();
    let child = m.create_window(1, "#32770", "child", 0, 0, 20, 20, 0x5000_0000, 0, 0).unwrap();
    m.get_mut(child).unwrap().parent = popup;
    assert!(!m.is_visible(child));
    let w = m.get_mut(popup).unwrap();
    assert!(!w.borderless_fullscreen((800, 600)));
    assert!(!w.set_visible(true));
    assert!(w.borderless_fullscreen((800, 600)));
    assert!(!w.borderless_fullscreen((1920, 1080)));
    w.x = 1;
    assert!(!w.borderless_fullscreen((800, 600)));
    assert!(m.is_visible(child));
    assert!(m.get_mut(popup).unwrap().set_visible(false));
    assert!(!m.is_visible(child));
    m.get_mut(child).unwrap().parent = child;
    assert!(!m.is_visible(child));
}

#[test]
fn same_class_name_resolves_to_each_process_callback() {
    let mut m = WindowManager::new();
    let atom = m.register_class(4, "Pump", 110, 0, 0);
    assert_ne!(atom, 0);
    assert_ne!(m.register_class(7, "Pump", 220, 0, 0), 0);
    assert!(m.class_by_atom(7, atom).is_none());
    let hwnd = m.create_window(7, "pump", "", 0, 0, 1, 1, 0, 0, 0).unwrap();
    let w = m.get(hwnd).unwrap();
    assert_eq!((w.owner_pid, w.wnd_proc), (7, 220));
}

#[test]
fn thread_posts_require_a_live_queue_and_never_reach_a_peer() {
    let mut m = WindowManager::new();
    assert_eq!(m.post_thread(7, 0x8050, 3, 5), Err(1444));
    m.ensure_queue(7);
    m.post_thread(7, 0x8050, 3, 5).unwrap();
    assert!(!m.has_messages_for_thread(9));
    let msg = m.peek_message_for_thread(7, u64::MAX, 0, 0, 0).unwrap();
    assert_eq!((msg.hwnd, msg.message, msg.wparam, msg.lparam), (0, 0x8050, 3, 5));
    m.retire_queue(7);
    assert!(m.is_message_queue_empty());
    assert_eq!(m.post_thread(7, 0x8050, 0, 0), Err(1444));
}

#[test]
fn owned_popup_paint_survives_peek_until_validation() {
    let mut wm = WindowManager::new();
    let owner = wm.create_window(1, "EDIT", "", 0, 0, 80, 40, 0, 0, 0).unwrap();
    let h = wm.create_window(1, "EDIT", "", 0, 0, 80, 40, 0x80000000, 0, 0).unwrap();
    wm.set_owner_tid(h, 7);
    let w = wm.get_mut(h).unwrap();
    w.parent = owner;
    w.wnd_proc = 123;
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [h, owner]);
    assert_eq!(wm.find(0, h, None, None, None), Some(owner));
    assert_eq!(wm.find(owner, 0, None, None, None), None);
    let area = WinRect { left: -5, top: 3, right: 90, bottom: 17 };
    assert!(wm.invalidate_rect(h, Some(area), true));
    assert!(wm.is_message_queue_empty());
    wm.get_mut(h).unwrap().set_visible(true);
    assert_eq!(wm.paint_status(7), (true, true));
    assert_eq!(wm.paint_status(7), (true, false));
    assert_eq!(wm.paint_status(8), (false, false));
    assert!(!wm.is_message_queue_empty());
    assert!(wm.peek_message_for_thread(8, 0, 0, 0, PM_REMOVE).is_none());
    assert!(wm.peek_message_for_thread(7, u64::MAX, 0, 0, PM_REMOVE).is_none());
    assert!(wm.peek_message_for_thread(7, 0, 20, 40, PM_REMOVE).is_none());
    wm.post_thread(7, 55, 0, 0).unwrap();
    assert_eq!(wm.peek_message(0, 0, 0, PM_REMOVE).unwrap().message, 55);
    for _ in 0..2 {
        assert_eq!(wm.peek_message(h, WM_PAINT, WM_PAINT, PM_REMOVE).unwrap().message, WM_PAINT);
    }
    wm.validate_rect(h, Some(WinRect { left: 10, right: 60, ..area }));
    wm.validate_rect(h, Some(WinRect { right: 20, ..area }));
    assert_eq!(wm.take_update(h), Some((WinRect { left: 60, right: 80, ..area }, true)));
    assert!(wm.is_message_queue_empty());
    wm.invalidate_rect(h, None, false);
    wm.destroy_window(h);
    assert!(wm.is_message_queue_empty());
}

#[test]
fn nested_input_and_presentation_share_only_the_matching_client() {
    let mut wm = WindowManager::new();
    let root = wm.create_window(1, "#32770", "", 20, 40, 320, 200, 0x90000000, 0, 7).unwrap();
    let child = wm.create_window(1, "EDIT", "", 0, 0, 320, 200, 0x50000000, 0, 0).unwrap();
    let nested = wm.create_window(1, "EDIT", "", 0, 0, 320, 200, 0x50000000, 0, 0).unwrap();
    let popup = wm.create_window(1, "EDIT", "", 0, 0, 320, 200, 0x80000000, 0, 8).unwrap();
    wm.get_mut(child).unwrap().parent = root;
    wm.get_mut(nested).unwrap().parent = child;
    wm.get_mut(popup).unwrap().parent = root;
    assert_eq!(wm.presentation_id(nested), Some(7));
    assert_eq!(wm.presentation_id(popup), Some(8));
    assert_eq!(wm.ancestor(popup, 2), Some(popup));
    assert_eq!(wm.ancestor(popup, 3), Some(root));
    assert!(!wm.is_child(root, popup));
    assert!(wm.is_child(root, nested));
    wm.get_mut(nested).unwrap().x = 16;
    assert_eq!(wm.presentation_id(nested), None);
    let point = WinPoint { x: 65, y: 80 };
    assert_eq!(wm.window_from_point(point), Some(nested));
    assert_eq!(wm.pointer_target(root, point), (nested, WinPoint { x: 29, y: 40 }));
    wm.focus_hwnd = nested;
    wm.set_capture(child);
    assert_eq!(wm.keyboard_target(root), nested);
    assert_eq!(wm.pointer_target(root, point).0, child);
    wm.set_capture(0);
    wm.get_mut(nested).unwrap().set_visible(false);
    assert_eq!(wm.keyboard_target(root), root);
    assert_eq!(wm.pointer_target(root, point).0, child);
    wm.get_mut(child).unwrap().parent = nested;
    assert_eq!(wm.ancestor(child, 2), None);
    assert_eq!(wm.presentation_id(child), None);
    wm.set_capture(child);
    wm.destroy_window(child);
    assert_eq!(wm.capture_hwnd, 0);
}

#[test]
fn unregister_and_reregister_class_preserves_other_atoms() {
    let mut wm = WindowManager::new();
    let a1 = wm.register_class(10, "Valve001", 0x1111, 0x2222, 0x33);
    let a2 = wm.register_class(10, "SDL_app", 0x4444, 0x5555, 0x66);
    assert_ne!(a1, 0);
    assert_ne!(a2, 0);
    assert_ne!(a1, a2);
    assert_eq!(wm.register_class(10, "valve001", 0x9999, 0, 0), 0);
    assert_eq!(wm.get_class(10, ClassId::Name("VALVE001")).map(|c| c.atom), Some(a1));
    assert_eq!(wm.get_class(10, ClassId::Atom(a2)).map(|c| c.wnd_proc), Some(0x4444));
    let hwnd = wm.create_window(10, ClassId::Atom(a1), "Steam", 0, 0, 100, 100, 0, 0, 1).unwrap();
    assert_eq!(wm.unregister_class(10, ClassId::Name("Valve001")), Err(1412));
    wm.destroy_window(hwnd);
    assert_eq!(wm.unregister_class(10, ClassId::Name("Valve001")), Ok(()));
    assert_eq!(wm.unregister_class(10, ClassId::Name("Valve001")), Err(1411));
    assert_eq!(wm.get_class(10, ClassId::Atom(a2)).map(|c| c.name.as_str()), Some("SDL_app"));
    let a3 = wm.register_class(10, "Valve001", 0x7777, 0x8888, 0x99);
    assert_ne!(a3, 0);
    assert_ne!(a3, a2);
    assert_eq!(wm.get_class(10, ClassId::Atom(a3)).map(|c| c.wnd_proc), Some(0x7777));
}

#[test]
fn subsurface_layout_clips_nested_child_to_ancestors() {
    let mut wm = WindowManager::new();
    let atom = wm.register_class(1, "CefHost", 0x1000, 0, 0);
    let root = wm.create_window(1, ClassId::Atom(atom), "Steam", 0, 0, 2560, 1600, 0x1000_0000, 0, 19).unwrap();
    let container = wm.create_window(1, ClassId::Atom(atom), "", 0, 0, 1, 1, 0x5001_0000, 0, 0).unwrap();
    let render = wm.create_window(1, ClassId::Atom(atom), "", 0, 0, 1280, 720, 0x5600_0000, 0, 0).unwrap();
    wm.get_mut(container).unwrap().parent = root;
    wm.get_mut(render).unwrap().parent = container;
    assert_eq!(wm.presentation_id(render), None);
    let (nid, clipped, own, vis) = wm.subsurface_layout(render).unwrap();
    assert_eq!((nid, own, vis), (19, (1280, 720), true));
    assert_eq!(clipped, WinRect { left: 0, top: 0, right: 1, bottom: 1 });
    {
        let c = wm.get_mut(container).unwrap();
        c.x = 1;
        c.y = 184;
        c.width = 2558;
        c.height = 1315;
    }
    {
        let r = wm.get_mut(render).unwrap();
        r.width = 2558;
        r.height = 1315;
    }
    let (nid, clipped, own, vis) = wm.subsurface_layout(render).unwrap();
    assert_eq!((nid, own, vis), (19, (2558, 1315), true));
    assert_eq!(clipped, WinRect { left: 1, top: 184, right: 2559, bottom: 1499 });
    wm.get_mut(container).unwrap().set_visible(false);
    assert!(!wm.subsurface_layout(render).unwrap().3);
}

#[test]
fn z_order_top_to_bottom_tracks_creation_raise_and_set_window_pos() {
    let mut wm = WindowManager::new();
    let atom = wm.register_class(1, "Steam", 0x1000, 0, 0);
    let main_w = wm.create_window(1, ClassId::Atom(atom), "Steam", 0, 0, 2560, 1600, 0x1000_0000, 0, 1).unwrap();
    let survey = wm.create_window(1, ClassId::Atom(atom), "Survey", 100, 100, 1200, 1000, 0x1000_0000, 0, 2).unwrap();
    let friends = wm.create_window(1, ClassId::Atom(atom), "Friends", 200, 200, 600, 1300, 0x1000_0000, 0, 3).unwrap();
    // Newest popup must appear FIRST in top-to-bottom Z-order so Chromium's
    // NativeWindowOcclusionTrackerWin does not consider popups occluded by main_w.
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [friends, survey, main_w]);
    assert_eq!(wm.find(0, 0, None, None, None), Some(friends));
    assert_eq!(wm.find(0, friends, None, None, None), Some(survey));
    assert_eq!(wm.find(0, survey, None, None, None), Some(main_w));
    assert_eq!(wm.find(0, main_w, None, None, None), None);
    wm.raise_window(main_w);
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [main_w, friends, survey]);
    wm.set_z_order(main_w, 1); // HWND_BOTTOM
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [friends, survey, main_w]);
    wm.set_z_order(survey, 0); // HWND_TOP
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [survey, friends, main_w]);
    wm.destroy_window(friends);
    assert_eq!(wm.top_level().collect::<Vec<_>>(), [survey, main_w]);
}

#[test]
fn retiring_child_thread_and_process_clears_singleton_message_windows() {
    let mut wm = WindowManager::new();
    let atom = wm.register_class(106, "Chrome_MessageWindow", 0x1000, 0, 0);
    let singleton = wm.create_window(106, ClassId::Atom(atom), "C:\\Steam\\htmlcache", 0, 0, 0, 0, 0, 0, 0).unwrap();
    let hwnd_message = (-3i64) as u64;
    wm.get_mut(singleton).unwrap().parent = hwnd_message;
    wm.set_owner_tid(singleton, 1113);
    let orphan = wm.create_window(106, ClassId::Atom(atom), "orphan", 0, 0, 10, 10, 0, 0, 0).unwrap();
    assert_eq!(
        wm.find(hwnd_message, 0, None, Some("Chrome_MessageWindow"), Some("C:\\Steam\\htmlcache")),
        Some(singleton)
    );
    for hwnd in wm.thread_windows(1113) {
        wm.destroy_window(hwnd);
    }
    wm.retire_queue(1113);
    assert_eq!(wm.find(hwnd_message, 0, None, Some("Chrome_MessageWindow"), Some("C:\\Steam\\htmlcache")), None);
    assert_eq!(wm.process_windows(106), [orphan]);
    for hwnd in wm.process_windows(106) {
        wm.destroy_window(hwnd);
    }
    wm.retire_process_classes(106);
    assert!(wm.process_windows(106).is_empty());
    assert!(wm.class_by_name(106, "Chrome_MessageWindow").is_none());
}

#[test]
fn supplied_handles_and_late_changes_are_local_to_each_manager() {
    let mut first = WindowManager::new();
    let mut second = WindowManager::new();
    for manager in [&mut first, &mut second] {
        let atom = manager.register_class(71, "Local", 123, 0, 0);
        for h in [0x30090, 0x30030, 0x30060] {
            assert_eq!(manager.create_window_with_hwnd(h, 71, atom, "Title", 0, 0, 100, 50, 0x10000000, 0, 0), Some(h));
        }
        assert_eq!(manager.process_windows(71), [0x30030, 0x30060, 0x30090]);
        assert_eq!(manager.top_level().next(), Some(0x30060));
        assert_eq!(manager.create_window(71, atom, "", 0, 0, 10, 10, 0, 0, 0), Some(0x300a0));
    }
    first.ensure_queue(77);
    let child = first.get_mut(0x30030).unwrap();
    child.style |= 0x40000000;
    child.owner_tid = 77;
    child.parent = 0x30090;
    child.x = 8;
    child.title = "Renamed".into();
    assert_eq!(first.thread_windows(77), [0x30030]);
    assert_eq!(first.find(0x30090, 0, None, None, Some("Renamed")), Some(0x30030));
    assert_eq!(first.screen_rect(0x30030).unwrap().left, 8);
    assert!(second.thread_windows(77).is_empty());
    first.retire_queue(77);
    assert_eq!(first.post_thread(77, 123, 0, 0), Err(1444));
    assert_eq!(first.thread_windows(77), [0x30030]);
    assert_eq!(first.destroy_window(0x30090), Some(0));
    assert!(first.get(0x30030).is_none());
    assert_eq!(second.get(0x30030).unwrap().title, "Title");
    drop(first);
    assert_eq!(second.top_level().count(), 4);
}

#[test]
fn raw_packet_history_evicts_only_the_oldest_handle() {
    let mut wm = WindowManager::new();
    let packet = |dx| RawInputPacket::Mouse { dx, dy: 3, button_flags: 0, button_data: 0 };
    let first = wm.push_raw_input(packet(0));
    let second = wm.push_raw_input(packet(1));
    for i in 2..257 {
        wm.push_raw_input(packet(i));
    }
    assert!(wm.get_raw_input(first).is_none());
    assert_eq!(wm.get_raw_input(second), Some(packet(1)));
}
