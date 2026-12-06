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
pub const WM_ACTIVATEAPP: u32 = 0x001C;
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
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_MOUSEHWHEEL: u32 = 0x020E;
pub const WM_INPUT: u32 = 0x00ff;
pub const PM_NOREMOVE: u32 = 0;
pub const PM_REMOVE: u32 = 1;

pub const RID_INPUT: u32 = 0x1000_0003;
pub const RID_HEADER: u32 = 0x1000_0005;
pub const RIM_TYPEMOUSE: u32 = 0;
pub const RIM_TYPEKEYBOARD: u32 = 1;
pub const RIDEV_REMOVE: u32 = 0x0000_0001;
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
    Mouse {
        dx: i32,
        dy: i32,
        button_flags: u16,
        button_data: u16,
    },
    Keyboard {
        make_code: u16,
        flags: u16,
        vkey: u16,
        message: u32,
    },
}

impl RawInputPacket {
    /// Encode into exact Win64 `RAWINPUT` (or `RAWINPUTHEADER` when `header_only`).
    pub fn encode(self, header_only: bool) -> ([u8; 48], usize) {
        let mut buf = [0u8; 48];
        let (dw_type, total_size) = match self {
            Self::Mouse { .. } => (RIM_TYPEMOUSE, 48usize),
            Self::Keyboard { .. } => (RIM_TYPEKEYBOARD, 40usize),
        };
        // RAWINPUTHEADER (24 bytes): dwType(0..4), dwSize(4..8), hDevice(8..16), wParam(16..24)
        buf[0..4].copy_from_slice(&dw_type.to_le_bytes());
        buf[4..8].copy_from_slice(&(total_size as u32).to_le_bytes());
        let hdevice: u64 = if dw_type == RIM_TYPEMOUSE { 0x1001 } else { 0x1002 };
        buf[8..16].copy_from_slice(&hdevice.to_le_bytes());
        if header_only {
            return (buf, 24);
        }
        match self {
            Self::Mouse { dx, dy, button_flags, button_data } => {
                // RAWMOUSE (24 bytes at offset 24):
                // usFlags(24..26)=0 (MOUSE_MOVE_RELATIVE), pad(26..28),
                // usButtonFlags(28..30), usButtonData(30..32), ulRawButtons(32..36),
                // lLastX(36..40), lLastY(40..44), ulExtraInformation(44..48)
                buf[28..30].copy_from_slice(&button_flags.to_le_bytes());
                buf[30..32].copy_from_slice(&button_data.to_le_bytes());
                buf[36..40].copy_from_slice(&dx.to_le_bytes());
                buf[40..44].copy_from_slice(&dy.to_le_bytes());
                (buf, 48)
            }
            Self::Keyboard { make_code, flags, vkey, message } => {
                // RAWKEYBOARD (16 bytes at offset 24):
                // MakeCode(24..26), Flags(26..28), Reserved(28..30), VKey(30..32),
                // Message(32..36), ExtraInformation(36..40)
                buf[24..26].copy_from_slice(&make_code.to_le_bytes());
                buf[26..28].copy_from_slice(&flags.to_le_bytes());
                buf[30..32].copy_from_slice(&vkey.to_le_bytes());
                buf[32..36].copy_from_slice(&message.to_le_bytes());
                (buf, 40)
            }
        }
    }
}

/// Map a USB HID / SDL scancode (`native_application::scancode`) to
/// `(Win32 VK code, AT Set-1 scancode, extended_key)`.
pub fn hid_scancode_to_win32(hid: u32) -> (u8, u8, bool) {
    match hid {
        4 => (b'A', 0x1E, false),
        5 => (b'B', 0x30, false),
        6 => (b'C', 0x2E, false),
        7 => (b'D', 0x20, false),
        8 => (b'E', 0x12, false),
        9 => (b'F', 0x21, false),
        10 => (b'G', 0x22, false),
        11 => (b'H', 0x23, false),
        12 => (b'I', 0x17, false),
        13 => (b'J', 0x24, false),
        14 => (b'K', 0x25, false),
        15 => (b'L', 0x26, false),
        16 => (b'M', 0x32, false),
        17 => (b'N', 0x31, false),
        18 => (b'O', 0x18, false),
        19 => (b'P', 0x19, false),
        20 => (b'Q', 0x10, false),
        21 => (b'R', 0x13, false),
        22 => (b'S', 0x1F, false),
        23 => (b'T', 0x14, false),
        24 => (b'U', 0x16, false),
        25 => (b'V', 0x2F, false),
        26 => (b'W', 0x11, false),
        27 => (b'X', 0x2D, false),
        28 => (b'Y', 0x15, false),
        29 => (b'Z', 0x2C, false),
        30 => (b'1', 0x02, false),
        31 => (b'2', 0x03, false),
        32 => (b'3', 0x04, false),
        33 => (b'4', 0x05, false),
        34 => (b'5', 0x06, false),
        35 => (b'6', 0x07, false),
        36 => (b'7', 0x08, false),
        37 => (b'8', 0x09, false),
        38 => (b'9', 0x0A, false),
        39 => (b'0', 0x0B, false),
        40 => (0x0D, 0x1C, false), // VK_RETURN
        41 => (0x1B, 0x01, false), // VK_ESCAPE
        42 => (0x08, 0x0E, false), // VK_BACK
        43 => (0x09, 0x0F, false), // VK_TAB
        44 => (0x20, 0x39, false), // VK_SPACE
        45 => (0xBD, 0x0C, false), // VK_OEM_MINUS
        46 => (0xBB, 0x0D, false), // VK_OEM_PLUS
        47 => (0xDB, 0x1A, false), // VK_OEM_4 '['
        48 => (0xDD, 0x1B, false), // VK_OEM_6 ']'
        49 => (0xDC, 0x2B, false), // VK_OEM_5 '\'
        51 => (0xBA, 0x27, false), // VK_OEM_1 ';'
        52 => (0xDE, 0x28, false), // VK_OEM_7 '\''
        53 => (0xC0, 0x29, false), // VK_OEM_3 '`'
        54 => (0xBC, 0x33, false), // VK_OEM_COMMA
        55 => (0xBE, 0x34, false), // VK_OEM_PERIOD
        56 => (0xBF, 0x35, false), // VK_OEM_2 '/'
        57 => (0x14, 0x3A, false), // VK_CAPITAL
        58..=67 => ((0x70 + (hid - 58)) as u8, (0x3B + (hid - 58)) as u8, false), // F1..F10
        68 => (0x7A, 0x57, false), // F11
        69 => (0x7B, 0x58, false), // F12
        71 => (0x91, 0x46, false), // VK_SCROLL
        73 => (0x2D, 0x52, true),  // VK_INSERT
        74 => (0x24, 0x47, true),  // VK_HOME
        75 => (0x21, 0x49, true),  // VK_PRIOR (PageUp)
        76 => (0x2E, 0x53, true),  // VK_DELETE
        77 => (0x23, 0x4F, true),  // VK_END
        78 => (0x22, 0x51, true),  // VK_NEXT (PageDown)
        79 => (0x27, 0x4D, true),  // VK_RIGHT
        80 => (0x25, 0x4B, true),  // VK_LEFT
        81 => (0x28, 0x50, true),  // VK_DOWN
        82 => (0x26, 0x48, true),  // VK_UP
        83 => (0x90, 0x45, false), // VK_NUMLOCK
        224 => (0xA2, 0x1D, false), // VK_LCONTROL
        225 => (0xA0, 0x2A, false), // VK_LSHIFT
        226 => (0xA4, 0x38, false), // VK_LMENU
        227 => (0x5B, 0x5B, true),  // VK_LWIN
        228 => (0xA3, 0x1D, true),  // VK_RCONTROL
        229 => (0xA1, 0x36, false), // VK_RSHIFT
        230 => (0xA5, 0x38, true),  // VK_RMENU
        231 => (0x5C, 0x5C, true),  // VK_RWIN
        _ => (0, 0, false),
    }
}

pub fn key_lparam(scancode: u8, extended: bool, down: bool, was_down: bool) -> u64 {
    let mut lp = 1u64 | (u64::from(scancode) << 16);
    if extended {
        lp |= 1 << 24;
    }
    if !down {
        lp |= (1 << 30) | (1 << 31);
    } else if was_down {
        lp |= 1 << 30;
    }
    lp
}

/// Translate a Win32 VK + shift/caps state into a UTF-16 `WM_CHAR` code unit.
pub fn vk_to_unicode_char(vk: u8, shift: bool, caps: bool) -> Option<u16> {
    let ch = match vk {
        b'A'..=b'Z' => {
            if shift ^ caps { vk } else { vk + 32 }
        }
        b'0' => if shift { b')' } else { b'0' },
        b'1' => if shift { b'!' } else { b'1' },
        b'2' => if shift { b'@' } else { b'2' },
        b'3' => if shift { b'#' } else { b'3' },
        b'4' => if shift { b'$' } else { b'4' },
        b'5' => if shift { b'%' } else { b'5' },
        b'6' => if shift { b'^' } else { b'6' },
        b'7' => if shift { b'&' } else { b'7' },
        b'8' => if shift { b'*' } else { b'8' },
        b'9' => if shift { b'(' } else { b'9' },
        0x08 | 0x09 | 0x0D | 0x1B | 0x20 => vk,
        0xBA => if shift { b':' } else { b';' },
        0xBB => if shift { b'+' } else { b'=' },
        0xBC => if shift { b'<' } else { b',' },
        0xBD => if shift { b'_' } else { b'-' },
        0xBE => if shift { b'>' } else { b'.' },
        0xBF => if shift { b'?' } else { b'/' },
        0xC0 => if shift { b'~' } else { b'`' },
        0xDB => if shift { b'{' } else { b'[' },
        0xDC => if shift { b'|' } else { b'\\' },
        0xDD => if shift { b'}' } else { b']' },
        0xDE => if shift { b'"' } else { b'\'' },
        _ => return None,
    };
    Some(u16::from(ch))
}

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
    pub owner_tid: u64,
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
    messages: VecDeque<(u64, WinMsg)>,
    raw_delta: (i32, i32),
    raw_inputs: BTreeMap<u64, RawInputPacket>,
    raw_order: VecDeque<u64>,
    next_raw_handle: u64,
    pub raw_mouse_enabled: bool,
    pub raw_keyboard_enabled: bool,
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
            raw_inputs: BTreeMap::new(),
            raw_order: VecDeque::new(),
            next_raw_handle: 0x0002_0000,
            raw_mouse_enabled: false,
            raw_keyboard_enabled: false,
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
        let class_info: Option<(String, u64)> = match class.into() {
            ClassId::Name(n) => self
                .class_by_name(n)
                .map(|c| (c.name.clone(), c.wnd_proc))
                .or_else(|| {
                    const BUILTIN_CLASSES: &[&str] = &[
                        "STATIC",
                        "BUTTON",
                        "EDIT",
                        "LISTBOX",
                        "COMBOBOX",
                        "SCROLLBAR",
                        "MDICLIENT",
                        "#32770",
                        "#32768",
                        "#32769",
                        "#32771",
                        "#32772",
                        "msctls_progress32",
                        "msctls_statusbar32",
                        "msctls_trackbar32",
                        "msctls_updown32",
                        "SysListView32",
                        "SysTreeView32",
                        "SysTabControl32",
                        "SysHeader32",
                        "SysLink",
                        "ToolbarWindow32",
                        "tooltips_class32",
                        "ReBarWindow32",
                        "ComboBoxEx32",
                        "RichEdit20W",
                        "RichEdit20A",
                        "RICHEDIT50W",
                    ];
                    BUILTIN_CLASSES
                        .iter()
                        .find(|b| b.eq_ignore_ascii_case(n))
                        .map(|_| (String::from(n), 0))
                }),
            ClassId::Atom(a) => self
                .class_by_atom(a)
                .map(|c| (c.name.clone(), c.wnd_proc))
                .or_else(|| {
                    match a {
                        0x8000 => Some((String::from("#32768"), 0)),
                        0x8001 => Some((String::from("#32769"), 0)),
                        0x8002 => Some((String::from("#32770"), 0)),
                        0x8003 => Some((String::from("#32771"), 0)),
                        0x8004 => Some((String::from("#32772"), 0)),
                        _ => None,
                    }
                }),
        };
        let (class_name, wnd_proc) = class_info?;
        let hwnd = self.next_hwnd;
        let window = WindowState {
            hwnd,
            native_id,
            class_name,
            wnd_proc,
            title: title.into(),
            x,
            y,
            width,
            height,
            visible: style & 0x1000_0000 != 0,
            style,
            ex_style,
            user_data: 0,
            owner_tid: 0,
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
        self.messages.retain(|(_, m)| m.hwnd != hwnd);
        Some(window.native_id)
    }
    pub fn set_owner_tid(&mut self, hwnd: u64, tid: u64) {
        if let Some(w) = self.windows.get_mut(&hwnd) {
            w.owner_tid = tid;
        }
    }
    pub fn post_message(&mut self, msg: WinMsg) {
        let target_tid = if msg.hwnd != 0 {
            self.windows.get(&msg.hwnd).map_or(0, |w| w.owner_tid)
        } else {
            0
        };
        self.messages.push_back((target_tid, msg));
    }
    pub fn post_message_for_thread(&mut self, target_tid: u64, msg: WinMsg) {
        self.messages.push_back((target_tid, msg));
    }
    pub fn post_quit(&mut self, code: i32) {
        self.post_quit_for_thread(0, code);
    }
    pub fn post_quit_for_thread(&mut self, target_tid: u64, code: i32) {
        self.messages.push_back((
            target_tid,
            WinMsg {
                message: WM_QUIT,
                wparam: code as u64,
                ..WinMsg::default()
            },
        ));
    }
    pub fn is_message_queue_empty(&self) -> bool {
        self.messages.is_empty()
    }
    pub fn has_messages_for_thread(&self, caller_tid: u64) -> bool {
        self.messages
            .iter()
            .any(|&(target_tid, _)| caller_tid == 0 || target_tid == 0 || target_tid == caller_tid)
    }
    pub fn peek_message(
        &mut self,
        hwnd_filter: u64,
        min: u32,
        max: u32,
        remove: u32,
    ) -> Option<WinMsg> {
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
        let at = self.messages.iter().position(|&(target_tid, m)| {
            (caller_tid == 0 || target_tid == 0 || target_tid == caller_tid)
                && (m.message == WM_QUIT
                    || ((hwnd_filter == 0
                        || hwnd_filter == m.hwnd
                        || (hwnd_filter == u64::MAX && m.hwnd == 0))
                        && ((min == 0 && max == 0) || (min..=max).contains(&m.message))))
        })?;
        if remove & PM_REMOVE != 0 {
            self.messages.remove(at).map(|(_, m)| m)
        } else {
            self.messages.get(at).map(|&(_, m)| m)
        }
    }
    pub fn set_key(&mut self, vk: u8, down: bool) {
        let state = &mut self.key_states[usize::from(vk)];
        let was_down = (*state & 0x80) != 0;
        let toggle = if down && !was_down && matches!(vk, 0x14 | 0x90 | 0x91) {
            (*state ^ 1) & 1
        } else {
            *state & 1
        };
        *state = (u8::from(down) << 7) | toggle;
        // Mirror left/right modifier keys into generic VK_SHIFT / VK_CONTROL / VK_MENU.
        match vk {
            0xA0 | 0xA1 => {
                let any = (self.key_states[0xA0] | self.key_states[0xA1]) & 0x80;
                self.key_states[0x10] = (self.key_states[0x10] & 1) | any;
            }
            0xA2 | 0xA3 => {
                let any = (self.key_states[0xA2] | self.key_states[0xA3]) & 0x80;
                self.key_states[0x11] = (self.key_states[0x11] & 1) | any;
            }
            0xA4 | 0xA5 => {
                let any = (self.key_states[0xA4] | self.key_states[0xA5]) & 0x80;
                self.key_states[0x12] = (self.key_states[0x12] & 1) | any;
            }
            _ => {}
        }
    }
    pub fn is_key_down(&self, vk: u8) -> bool {
        self.key_states[usize::from(vk)] & 0x80 != 0
    }
    pub fn is_key_toggled(&self, vk: u8) -> bool {
        self.key_states[usize::from(vk)] & 1 != 0
    }
    pub fn mouse_wparam_modifiers(&self) -> u64 {
        let mut mk = 0u64;
        if self.is_key_down(0x01) { mk |= 0x0001; } // MK_LBUTTON
        if self.is_key_down(0x02) { mk |= 0x0002; } // MK_RBUTTON
        if self.is_key_down(0x10) { mk |= 0x0004; } // MK_SHIFT
        if self.is_key_down(0x11) { mk |= 0x0008; } // MK_CONTROL
        if self.is_key_down(0x04) { mk |= 0x0010; } // MK_MBUTTON
        if self.is_key_down(0x05) { mk |= 0x0020; } // MK_XBUTTON1
        if self.is_key_down(0x06) { mk |= 0x0040; } // MK_XBUTTON2
        mk
    }
    pub fn push_raw_input(&mut self, pkt: RawInputPacket) -> u64 {
        const MAX_RAW_INPUTS: usize = 256;
        while self.raw_order.len() >= MAX_RAW_INPUTS {
            if let Some(old) = self.raw_order.pop_front() {
                self.raw_inputs.remove(&old);
            }
        }
        let h = self.next_raw_handle;
        self.next_raw_handle = h.wrapping_add(16).max(0x0002_0000);
        self.raw_inputs.insert(h, pkt);
        self.raw_order.push_back(h);
        h
    }
    pub fn get_raw_input(&self, handle: u64) -> Option<RawInputPacket> {
        self.raw_inputs.get(&handle).copied()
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

#[cfg(test)]
mod thread_queue_tests {
    use super::*;

    #[test]
    fn per_thread_message_queue_isolates_window_owners() {
        let mut wm = WindowManager::new();
        assert_ne!(wm.register_class("MsgWnd", 0x1000, 0, 0), 0);
        let hwnd1 = wm.create_window("MsgWnd", "", 0, 0, 10, 10, 0, 0, 0).unwrap();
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
