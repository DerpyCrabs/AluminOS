use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    vec::Vec,
};
use core::mem::size_of;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WinRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WinPoint {
    pub x: i32,
    pub y: i32,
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

pub const WM_CREATE: u32 = 0x0001;
pub const WM_DESTROY: u32 = 0x0002;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUIT: u32 = 0x0012;
pub const WM_NCCREATE: u32 = 0x0081;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_INPUT: u32 = 0x00ff;
pub const PM_NOREMOVE: u32 = 0;
pub const PM_REMOVE: u32 = 1;

pub struct WindowClass {
    pub atom: u16,
    pub name: String,
    pub wnd_proc: u64,
    pub instance: u64,
    pub style: u32,
}
pub struct WindowState {
    pub hwnd: u64,
    pub native_id: u64,
    pub class_name: String,
    pub wnd_proc: u64,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub visible: bool,
    pub style: u32,
    pub ex_style: u32,
    pub user_data: u64,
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

pub struct WindowManager {
    classes: Vec<WindowClass>,
    windows: BTreeMap<u64, WindowState>,
    next_hwnd: u64,
    messages: VecDeque<WinMsg>,
    raw_delta: (i32, i32),
    pub foreground_hwnd: u64,
    pub focus_hwnd: u64,
    pub cursor_pos: WinPoint,
    pub relative_mouse: bool,
    pub key_states: [u8; 256],
}
impl Default for WindowManager {
    fn default() -> Self {
        Self::new()
    }
}
impl WindowManager {
    pub fn new() -> Self {
        Self {
            classes: Vec::new(),
            windows: BTreeMap::new(),
            next_hwnd: 0x0001_0000,
            messages: VecDeque::new(),
            raw_delta: (0, 0),
            foreground_hwnd: 0,
            focus_hwnd: 0,
            cursor_pos: WinPoint::default(),
            relative_mouse: false,
            key_states: [0; 256],
        }
    }
    pub fn register_class(&mut self, name: &str, wnd_proc: u64, instance: u64, style: u32) -> u16 {
        if name.is_empty() || self.class_by_name(name).is_some() {
            return 0;
        }
        let Ok(atom) = u16::try_from(self.classes.len() + 1) else {
            return 0;
        };
        self.classes.push(WindowClass {
            atom,
            name: name.into(),
            wnd_proc,
            instance,
            style,
        });
        atom
    }
    pub fn class_by_name(&self, name: &str) -> Option<&WindowClass> {
        self.classes
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }
    pub fn class_by_atom(&self, atom: u16) -> Option<&WindowClass> {
        self.classes.get(usize::from(atom.checked_sub(1)?))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn create_window<'a>(
        &mut self,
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
        if native_id != 0 && self.hwnd_for_native(native_id).is_some() {
            return None;
        }
        let class = match class.into() {
            ClassId::Name(n) => self.class_by_name(n),
            ClassId::Atom(a) => self.class_by_atom(a),
        }?;
        let hwnd = self.next_hwnd;
        let window = WindowState {
            hwnd,
            native_id,
            class_name: class.name.clone(),
            wnd_proc: class.wnd_proc,
            title: title.into(),
            x,
            y,
            width,
            height,
            visible: style & 0x1000_0000 != 0,
            style,
            ex_style,
            user_data: 0,
        };
        self.next_hwnd = hwnd.checked_add(16)?;
        self.windows.insert(hwnd, window);
        Some(hwnd)
    }
    pub fn get(&self, hwnd: u64) -> Option<&WindowState> {
        self.windows.get(&hwnd)
    }
    pub fn get_mut(&mut self, hwnd: u64) -> Option<&mut WindowState> {
        self.windows.get_mut(&hwnd)
    }
    pub fn native_id(&self, hwnd: u64) -> Option<u64> {
        Some(self.get(hwnd)?.native_id)
    }
    pub fn hwnd_for_native(&self, native_id: u64) -> Option<u64> {
        self.windows
            .values()
            .find(|w| w.native_id == native_id)
            .map(|w| w.hwnd)
    }
    pub fn destroy_window(&mut self, hwnd: u64) -> Option<u64> {
        let window = self.windows.remove(&hwnd)?;
        if self.foreground_hwnd == hwnd {
            self.foreground_hwnd = 0;
        }
        if self.focus_hwnd == hwnd {
            self.focus_hwnd = 0;
        }
        self.messages.retain(|m| m.hwnd != hwnd);
        Some(window.native_id)
    }
    pub fn post_message(&mut self, msg: WinMsg) {
        self.messages.push_back(msg);
    }
    pub fn post_quit(&mut self, code: i32) {
        self.post_message(WinMsg {
            message: WM_QUIT,
            wparam: code as u64,
            ..WinMsg::default()
        });
    }
    pub fn peek_message(
        &mut self,
        hwnd_filter: u64,
        min: u32,
        max: u32,
        remove: u32,
    ) -> Option<WinMsg> {
        let at = self.messages.iter().position(|m| {
            m.message == WM_QUIT
                || ((hwnd_filter == 0
                    || hwnd_filter == m.hwnd
                    || (hwnd_filter == u64::MAX && m.hwnd == 0))
                    && ((min == 0 && max == 0) || (min..=max).contains(&m.message)))
        })?;
        if remove & PM_REMOVE != 0 {
            self.messages.remove(at)
        } else {
            self.messages.get(at).copied()
        }
    }
    pub fn set_key(&mut self, vk: u8, down: bool) {
        let state = &mut self.key_states[usize::from(vk)];
        *state = (*state & 0x7f) | (u8::from(down) << 7);
    }
    pub fn is_key_down(&self, vk: u8) -> bool {
        self.key_states[usize::from(vk)] & 0x80 != 0
    }
    pub fn push_raw_mouse_delta(&mut self, dx: i32, dy: i32) {
        self.raw_delta.0 = self.raw_delta.0.saturating_add(dx);
        self.raw_delta.1 = self.raw_delta.1.saturating_add(dy);
    }
    pub fn take_raw_mouse_delta(&mut self) -> (i32, i32) {
        core::mem::take(&mut self.raw_delta)
    }
}

const STANDARD_DISPLAY_MODES: &[(u32, u32)] = &[
    (2560, 1440),
    (1920, 1200),
    (1920, 1080),
    (1600, 900),
    (1440, 900),
    (1280, 800),
    (1280, 720),
    (1024, 768),
    (800, 600),
    (640, 480),
];

/// Enumerates standard Win32 display modes up to the physical output extent.
/// `u32::MAX` (`ENUM_CURRENT_SETTINGS`) returns `active`; `u32::MAX - 1`
/// (`ENUM_REGISTRY_SETTINGS`) returns `native`; `0..` returns `native` first
/// followed by standard resolutions that fit within `native`.
pub fn display_mode_for_index(
    native: (u32, u32),
    active: (u32, u32),
    mode_num: u32,
) -> Option<(u32, u32)> {
    if mode_num == u32::MAX {
        return Some(active);
    }
    if mode_num == u32::MAX - 1 || mode_num == 0 {
        return Some(native);
    }
    let mut idx = 1u32;
    for &(w, h) in STANDARD_DISPLAY_MODES {
        if (w, h) == native || w > native.0 || h > native.1 {
            continue;
        }
        if idx == mode_num {
            return Some((w, h));
        }
        idx += 1;
    }
    None
}
