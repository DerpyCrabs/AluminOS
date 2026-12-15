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

// Damage belongs to the window queue, even before a window has a backing DC.
#[derive(Default)]
struct UpdateRegion {
    pieces: Vec<WinRect>,
    erase: bool,
    seen: bool,
}

impl WinRect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let r = Self {
            left: self.left.max(other.left), top: self.top.max(other.top),
            right: self.right.min(other.right), bottom: self.bottom.min(other.bottom),
        };
        (r.left < r.right && r.top < r.bottom).then_some(r)
    }
}

impl UpdateRegion {
    fn bounds(&self) -> Option<WinRect> {
        self.pieces.iter().copied().reduce(|a, b| WinRect {
            left: a.left.min(b.left), top: a.top.min(b.top),
            right: a.right.max(b.right), bottom: a.bottom.max(b.bottom),
        })
    }

    fn subtract(&mut self, area: WinRect) {
        for i in (0..self.pieces.len()).rev() {
            let r = self.pieces[i];
            let Some(cut) = r.intersect(area) else { continue };
            self.pieces.swap_remove(i);
            let band = WinRect { top: cut.top, bottom: cut.bottom, ..r };
            for piece in [
                WinRect { bottom: cut.top, ..r }, WinRect { top: cut.bottom, ..r },
                WinRect { right: cut.left, ..band }, WinRect { left: cut.right, ..band },
            ] {
                if piece.left < piece.right && piece.top < piece.bottom {
                    self.pieces.push(piece);
                }
            }
        }
    }
}

pub struct WindowManager {
    updates: BTreeMap<u64, UpdateRegion>,
    classes: Vec<WindowClass>,
    next_atom: u16,
    queues: alloc::collections::BTreeSet<u64>,
    windows: BTreeMap<u64, WindowState>,
    z_order: Vec<u64>,
    next_hwnd: u64,
    messages: VecDeque<(u64, WinMsg)>,
    raw_delta: (i32, i32),
    raw_inputs: BTreeMap<u64, RawInputPacket>,
    raw_order: VecDeque<u64>,
    next_raw_handle: u64,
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
impl WindowManager {
    pub fn new() -> Self {
        Self {
            updates: BTreeMap::new(),
            classes: Vec::new(),
            next_atom: 1,
            queues: alloc::collections::BTreeSet::new(),
            windows: BTreeMap::new(),
            z_order: Vec::new(),
            next_hwnd: 0x0001_0000,
            messages: VecDeque::new(),
            raw_delta: (0, 0),
            raw_inputs: BTreeMap::new(),
            raw_order: VecDeque::new(),
            next_raw_handle: 0x0002_0000,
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
    pub fn register_class(&mut self, pid: u32, name: &str, wnd_proc: u64, instance: u64, style: u32) -> u16 {
        if name.is_empty() || self.class_by_name(pid, name).is_some() {
            return 0;
        }
        let atom = self.next_atom;
        if atom == 0 {
            return 0;
        }
        self.next_atom = atom.wrapping_add(1);
        self.classes.push(WindowClass {
            pid,
            atom,
            name: name.into(),
            wnd_proc,
            instance,
            style,
        });
        atom
    }
    pub fn class_by_name(&self, pid: u32, name: &str) -> Option<&WindowClass> {
        self.classes
            .iter()
            .find(|c| c.pid == pid && c.name.eq_ignore_ascii_case(name))
    }
    pub fn class_by_atom(&self, pid: u32, atom: u16) -> Option<&WindowClass> {
        if atom == 0 {
            return None;
        }
        self.classes.iter().find(|c| c.pid == pid && c.atom == atom)
    }
    pub fn get_class<'a>(&self, pid: u32, class: impl Into<ClassId<'a>>) -> Option<&WindowClass> {
        match class.into() {
            ClassId::Name(name) => self.class_by_name(pid, name),
            ClassId::Atom(atom) => self.class_by_atom(pid, atom),
        }
    }
    pub fn unregister_class<'a>(
        &mut self,
        pid: u32,
        class: impl Into<ClassId<'a>>,
    ) -> Result<(), u32> {
        let idx = match class.into() {
            ClassId::Name(name) => self
                .classes
                .iter()
                .position(|c| c.pid == pid && c.name.eq_ignore_ascii_case(name)),
            ClassId::Atom(atom) if atom != 0 => self
                .classes
                .iter()
                .position(|c| c.pid == pid && c.atom == atom),
            ClassId::Atom(_) => None,
        }
        .ok_or(1411u32)?;
        let class_name = &self.classes[idx].name;
        if self
            .windows
            .values()
            .any(|w| w.owner_pid == pid && w.class_name.eq_ignore_ascii_case(class_name))
        {
            return Err(1412);
        }
        self.classes.remove(idx);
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
        let hwnd = self.next_hwnd;
        let next = hwnd.checked_add(16)?;
        let created = self.create_window_with_hwnd(
            hwnd, pid, class, title, x, y, width, height, style, ex_style, native_id,
        )?;
        self.next_hwnd = next;
        Some(created)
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
        if hwnd == 0 || self.windows.contains_key(&hwnd) {
            return None;
        }
        if native_id != 0 && self.hwnd_for_native(native_id).is_some() {
            return None;
        }
        let class_info: Option<(String, u64)> = match class.into() {
            ClassId::Name(n) => self
                .class_by_name(pid, n)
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
                .class_by_atom(pid, a)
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
        let class_atom = self.class_by_name(pid, &class_name).map_or(0, |c| c.atom);
        let window = WindowState {
            owner_pid: pid,
            class_atom,
            parent: 0,
            has_menu: false,
            hwnd,
            native_id,
            class_name,
            wnd_proc,
            title: title.into(),
            x,
            y,
            width,
            height,
            style,
            ex_style,
            user_data: 0,
            owner_tid: 0,
            dpi_context: -1,
            client_decorated: style & 0x4000_0000 == 0 && style & 0x00C0_0000 != 0x00C0_0000,
            dwm_extended: false,
            nc_probed: false,
            nc_frame: None,
        };
        if let Some(after) = hwnd.checked_add(16) {
            if after > self.next_hwnd {
                self.next_hwnd = after;
            }
        }
        self.windows.insert(hwnd, window);
        self.z_order.insert(0, hwnd);
        Some(hwnd)
    }
    pub fn raise_window(&mut self, hwnd: u64) {
        if let Some(pos) = self.z_order.iter().position(|&h| h == hwnd) {
            if pos != 0 {
                self.z_order.remove(pos);
                self.z_order.insert(0, hwnd);
            }
        }
    }
    pub fn set_z_order(&mut self, hwnd: u64, insert_after: u64) {
        let Some(pos) = self.z_order.iter().position(|&h| h == hwnd) else { return };
        match insert_after {
            0 | 0xFFFF_FFFF_FFFF_FFFF | 0xFFFF_FFFF_FFFF_FFFE => {
                // HWND_TOP, HWND_TOPMOST, HWND_NOTOPMOST -> move to front
                if pos != 0 {
                    self.z_order.remove(pos);
                    self.z_order.insert(0, hwnd);
                }
            }
            1 => {
                // HWND_BOTTOM -> move to back
                let last = self.z_order.len().saturating_sub(1);
                if pos != last {
                    self.z_order.remove(pos);
                    self.z_order.push(hwnd);
                }
            }
            target if target != hwnd => {
                if self.z_order.contains(&target) {
                    self.z_order.remove(pos);
                    if let Some(tpos) = self.z_order.iter().position(|&h| h == target) {
                        self.z_order.insert(tpos + 1, hwnd);
                    } else {
                        self.z_order.push(hwnd);
                    }
                }
            }
            _ => {}
        }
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
    /// Mouse capture belongs to the window, independently of keyboard focus.
    pub fn set_capture(&mut self, hwnd: u64) -> u64 {
        if hwnd != 0 && self.get(hwnd).is_none() {
            return 0;
        }
        core::mem::replace(&mut self.capture_hwnd, hwnd)
    }

    pub fn is_child(&self, parent: u64, mut hwnd: u64) -> bool {
        if parent == 0 || parent == hwnd || self.get(parent).is_none() {
            return false;
        }
        for _ in 0..self.windows.len() {
            let Some(w) = self.get(hwnd) else { break };
            if w.style & 0x4000_0000 == 0 { break; }
            if w.parent == parent { return true; }
            hwnd = w.parent;
        }
        false
    }

    pub fn ancestor(&self, mut hwnd: u64, flags: u32) -> Option<u64> {
        if !matches!(flags, 1..=3) { return None; }
        for _ in 0..self.windows.len() {
            let w = self.get(hwnd)?;
            let parent = if flags == 3 { w.parent } else { w.search_parent() };
            if flags == 1 { return Some(if parent == 0 { DESKTOP_WINDOW } else { parent }); }
            if parent == 0 || parent == DESKTOP_WINDOW { return Some(hwnd); }
            hwnd = parent;
        }
        None
    }

    /// The native presenter targets a whole client. Only coextensive child
    /// windows may share it. A smaller child needs a separate composition layer.
    pub fn presentation_id(&self, mut hwnd: u64) -> Option<u64> {
        for _ in 0..self.windows.len() {
            let w = self.get(hwnd)?;
            if w.native_id != 0 { return Some(w.native_id); }
            if w.style & 0x4000_0000 == 0 || w.x != 0 || w.y != 0 { return None; }
            let parent = self.get(w.parent)?;
            let client = parent.client_rect();
            let size = (w.width, w.height);
            if size != (parent.width, parent.height)
                && size != (client.right as u32, client.bottom as u32)
            {
                return None;
            }
            hwnd = w.parent;
        }
        None
    }

    /// Computes the presentation anchor for a non-coextensive child window
    /// (such as an embedded Chromium `<webview>` HWND). Returns the owning
    /// top-level native window ID, the child's client-relative rectangle inside
    /// that root clipped by every intermediate child container, the child's own
    /// pixel dimensions, and whether the entire ancestor chain is visible.
    pub fn subsurface_layout(&self, hwnd: u64) -> Option<(u64, WinRect, (u32, u32), bool)> {
        let leaf = self.get(hwnd)?;
        if leaf.native_id != 0 || leaf.style & 0x4000_0000 == 0 {
            return None;
        }
        let own_size = (leaf.width, leaf.height);
        let mut cur = hwnd;
        let mut rect = WinRect {
            left: 0,
            top: 0,
            right: leaf.width as i32,
            bottom: leaf.height as i32,
        };
        for _ in 0..self.windows.len() {
            let w = self.get(cur)?;
            if w.native_id != 0 {
                let visible = self.is_visible(hwnd);
                return Some((w.native_id, rect, own_size, visible));
            }
            if w.style & 0x4000_0000 == 0 {
                return None;
            }
            let parent = self.get(w.parent)?;
            let pc = parent.client_rect();
            let shifted = WinRect {
                left: rect.left.saturating_add(w.x),
                top: rect.top.saturating_add(w.y),
                right: rect.right.saturating_add(w.x),
                bottom: rect.bottom.saturating_add(w.y),
            };
            rect = WinRect {
                left: shifted.left.max(0),
                top: shifted.top.max(0),
                right: shifted.right.min(pc.right).max(shifted.left.max(0)),
                bottom: shifted.bottom.min(pc.bottom).max(shifted.top.max(0)),
            };
            cur = w.parent;
        }
        None
    }

    pub fn keyboard_target(&self, root: u64) -> u64 {
        let focused = self.focus_hwnd;
        if self.is_child(root, focused) && self.is_visible(focused) { focused } else { root }
    }

    pub fn pointer_target(&self, root: u64, pt: WinPoint) -> (u64, WinPoint) {
        let capture = self.capture_hwnd;
        let target = if capture == root || self.is_child(root, capture) {
            capture
        } else {
            self.hit_child(root, pt)
        };
        let origin = self.translation(target, 0).unwrap_or_default();
        (target, WinPoint { x: pt.x.saturating_sub(origin.x), y: pt.y.saturating_sub(origin.y) })
    }

    fn hit_child(&self, mut target: u64, pt: WinPoint) -> u64 {
        for _ in 0..self.windows.len() {
            let Some(child) = self.windows.values().rev().find(|w| {
                w.parent == target && w.style & 0x4000_0000 != 0 && self.hit(w, pt)
            }) else { break };
            target = child.hwnd;
        }
        target
    }

    fn hit(&self, w: &WindowState, pt: WinPoint) -> bool {
        w.visible() && w.style & 0x0800_0000 == 0 && w.ex_style & 0x20 == 0
            && self.screen_rect(w.hwnd).is_some_and(|r| {
                pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
            })
    }

    pub fn window_from_point(&self, pt: WinPoint) -> Option<u64> {
        let accepts = |w: &&WindowState| w.native_id != 0 && self.hit(w, pt);
        let root = self.get(self.foreground_hwnd).filter(accepts)
            .or_else(|| self.z_order.iter().filter_map(|&h| self.windows.get(&h)).find(accepts))?;
        Some(self.hit_child(root.hwnd, pt))
    }

    pub fn all(&self) -> impl Iterator<Item = &WindowState> {
        self.windows.values()
    }

    pub fn hwnd_for_native(&self, native_id: u64) -> Option<u64> {
        self.windows
            .values()
            .find(|w| w.native_id == native_id)
            .map(|w| w.hwnd)
    }
    pub fn descendants(&self, ancestor: u64) -> Vec<u64> {
        self.windows
            .keys()
            .copied()
            .filter(|&h| h != ancestor && self.is_child(ancestor, h))
            .collect()
    }
    pub fn clear_hidden_input_targets(&mut self, hwnd: u64) {
        if self.foreground_hwnd == hwnd || self.is_child(hwnd, self.foreground_hwnd) {
            self.foreground_hwnd = 0;
        }
        if self.focus_hwnd == hwnd || self.is_child(hwnd, self.focus_hwnd) {
            self.focus_hwnd = 0;
        }
        if self.capture_hwnd == hwnd || self.is_child(hwnd, self.capture_hwnd) {
            self.capture_hwnd = 0;
        }
    }
    pub fn destroy_window(&mut self, hwnd: u64) -> Option<u64> {
        let window = self.windows.remove(&hwnd)?;
        self.z_order.retain(|&h| h != hwnd);
        self.updates.remove(&hwnd);
        if self.foreground_hwnd == hwnd {
            self.foreground_hwnd = 0;
        }
        if self.capture_hwnd == hwnd { self.capture_hwnd = 0; }
        if self.focus_hwnd == hwnd {
            self.focus_hwnd = 0;
        }
        self.messages.retain(|(_, m)| m.hwnd != hwnd);
        Some(window.native_id)
    }
    pub fn set_owner_tid(&mut self, hwnd: u64, tid: u64) {
        if let Some(w) = self.windows.get_mut(&hwnd) {
            w.owner_tid = tid;
            self.queues.insert(tid);
        }
    }
    pub fn ensure_queue(&mut self, tid: u64) {
        self.queues.insert(tid);
    }

    pub fn retire_queue(&mut self, tid: u64) {
        self.queues.remove(&tid);
        self.updates.retain(|h, _| self.windows[h].owner_tid != tid);
        self.messages.retain(|(target, _)| *target != tid);
    }

    pub fn thread_windows(&self, tid: u64) -> Vec<u64> {
        self.windows
            .values()
            .filter(|w| tid != 0 && w.owner_tid == tid)
            .map(|w| w.hwnd)
            .collect()
    }

    pub fn process_windows(&self, pid: u32) -> Vec<u64> {
        self.windows
            .values()
            .filter(|w| pid != 0 && w.owner_pid == pid)
            .map(|w| w.hwnd)
            .collect()
    }

    pub fn retire_process_classes(&mut self, pid: u32) {
        self.classes.retain(|c| c.pid != pid);
    }

    pub fn post_thread(&mut self, tid: u64, message: u32, wparam: u64, lparam: u64) -> Result<(), u32> {
        if tid == 0 || !self.queues.contains(&tid) {
            return Err(1444); // ERROR_INVALID_THREAD_ID
        }
        self.post_message_for_thread(tid, WinMsg { message, wparam, lparam, ..WinMsg::default() });
        Ok(())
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
    pub fn invalidate_rect(&mut self, hwnd: u64, rect: Option<WinRect>, erase: bool) -> bool {
        let Some(window) = self.get(hwnd) else { return false };
        let full = window.client_rect();
        let Some(area) = rect.unwrap_or(full).intersect(full) else { return true };
        let update = self.updates.entry(hwnd).or_default();
        if area == full {
            update.pieces.clear();
        } else {
            update.subtract(area);
        }
        update.pieces.push(area);
        update.erase |= erase;
        update.seen = false;
        true
    }

    pub fn validate_rect(&mut self, hwnd: u64, rect: Option<WinRect>) -> bool {
        if let Some(area) = rect && let Some(update) = self.updates.get_mut(&hwnd) {
            update.subtract(area);
            if !update.pieces.is_empty() { return true; }
        }
        self.updates.remove(&hwnd);
        self.windows.contains_key(&hwnd)
    }

    pub fn update_rect(&self, hwnd: u64) -> Option<(WinRect, bool)> {
        let update = self.updates.get(&hwnd)?;
        Some((update.bounds()?, update.erase))
    }

    pub fn take_update(&mut self, hwnd: u64) -> Option<(WinRect, bool)> {
        let update = self.updates.remove(&hwnd)?;
        Some((update.bounds()?, update.erase))
    }

    fn paintable(&self, hwnd: u64, tid: u64) -> bool {
        let w = &self.windows[&hwnd];
        w.wnd_proc != 0 && (tid == 0 || w.owner_tid == tid) && self.is_visible(hwnd)
    }

    pub fn paint_status(&mut self, tid: u64) -> (bool, bool) {
        let mut pending = false;
        let mut fresh = false;
        for (&hwnd, update) in &self.updates {
            if self.paintable(hwnd, tid) {
                pending = true;
                fresh |= !update.seen;
            }
        }
        if fresh {
            for (&hwnd, update) in &mut self.updates {
                if self.windows[&hwnd].owner_tid == tid { update.seen = true; }
            }
        }
        (pending, fresh)
    }

    pub fn is_message_queue_empty(&self) -> bool {
        self.messages.is_empty() && !self.updates.keys().any(|&h| self.paintable(h, 0))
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
        });
        let Some(at) = at else {
            if (min != 0 || max != 0) && !(min..=max).contains(&WM_PAINT) { return None; }
            // Removing a synthetic WM_PAINT does not validate the region.
            let hwnd = self.updates.keys().copied().find(|&h|
                (hwnd_filter == 0 || hwnd_filter == h) && self.paintable(h, caller_tid))?;
            self.updates.get_mut(&hwnd)?.seen = true;
            return Some(WinMsg { hwnd, message: WM_PAINT, pt: self.cursor_pos, ..WinMsg::default() });
        };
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
    let rights: u32 = match handle {
        WINDOW_STATION => 0x0002_030f, // READ_CONTROL | 0x307 | CREATE_DESKTOP
        INPUT_DESKTOP => 0x0002_00c3, // READ_CONTROL, enumerate, read/write, create window
        _ => return Err(6),
    };
    object_descriptor(&owner_acl(rights), fields)
}

pub fn owner_acl(rights: u32) -> Vec<u8> {
    let mut acl = alloc::vec![2, 0, 28, 0, 1, 0, 0, 0, 0, 0, 20, 0];
    acl.extend_from_slice(&rights.to_le_bytes());
    acl.extend_from_slice(&SESSION_SID);
    acl
}

pub fn object_descriptor(acl: &[u8], fields: u32) -> Result<Vec<u8>, u32> {
    if fields == 0 { return Err(87); }
    // Private objects without an explicit mandatory label have no SACL.
    if fields & !0x17 != 0 { return Err(50); }
    let mut sd = alloc::vec![0u8; 44];
    sd[0] = 1;
    sd[3] = 0x80; // SE_SELF_RELATIVE
    for (field, index, offset) in [(1, 4, 20), (2, 8, 32)] {
        if fields & field != 0 {
            sd[index] = offset as u8;
            sd[offset..offset+12].copy_from_slice(&SESSION_SID);
        }
    }
    if fields & 4 != 0 {
        sd[2] = 4;
        sd[16] = 44;
        sd.extend_from_slice(acl);
    }
    Ok(sd)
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

/// One set of non-client metrics for rect adjustment, coordinate conversion
/// and GetSystemMetrics[ForDpi]. Screen dimensions are already in pixels.
pub fn metric(index: i32, dpi: u32, screen: (u32, u32)) -> i32 {
    let logical = match index {
        0 | 16 | 78 => return screen.0 as i32,
        1 | 17 | 79 => return screen.1 as i32,
        80 => return 1,
        2 | 3 | 9 | 10 | 20 | 21 => 17,
        4 => 23,
        5 | 6 => 1,
        7 | 8 => 3,
        11..=14 => 32,
        15 => 20,
        32 | 33 => 4,
        45 | 46 => 2,
        49 | 50 => 16,
        51 => 19,
        _ => return 0,
    };
    ((logical * u64::from(dpi) + 48) / 96) as i32
}

pub fn adjust_rect(mut r: WinRect, style: u32, menu: bool, ex: u32, dpi: u32) -> Option<WinRect> {
    if dpi == 0 { return None; }
    let metric = |n| metric(n, dpi, (0, 0));
    let frame = if style & 0x40000 != 0 { metric(32) }
        else if style & 0x400000 != 0 || ex & 1 != 0 { metric(7) }
        else if style & 0x800000 != 0 || ex & 0x20000 != 0 { metric(5) }
        else { 0 };
    let edge = frame + if ex & 0x200 != 0 { metric(45) } else { 0 };
    let caption = if style & 0xc00000 != 0xc00000 { 0 }
        else if ex & 0x80 != 0 { metric(51) } else { metric(4) };
    r.left = r.left.checked_sub(edge)?;
    r.right = r.right.checked_add(edge)?;
    r.top = r.top.checked_sub(edge + caption + if menu { metric(15) } else { 0 })?;
    r.bottom = r.bottom.checked_add(edge)?;
    Some(r)
}

impl WindowManager {
    /// Enumerates top-level windows in Win32 top-to-bottom Z-order.
    pub fn top_level(&self) -> impl Iterator<Item=u64> + '_ {
        self.z_order
            .iter()
            .filter_map(|&h| self.windows.get(&h))
            .filter(|w| w.search_parent() == 0)
            .map(|w| w.hwnd)
    }

    /// Searches child or top-level siblings in top-to-bottom Z-order after `after`.
    pub fn find(&self, parent:u64, after:u64, atom:Option<u16>, class:Option<&str>, title:Option<&str>) -> Option<u64> {
        let start = if after != 0 {
            if self.get(after)?.search_parent() != parent { return None; }
            self.z_order.iter().position(|&h| h == after)? + 1
        } else {
            0
        };
        self.z_order[start..]
            .iter()
            .filter_map(|&h| self.windows.get(&h))
            .find(|w| w.search_parent() == parent
                && atom.is_none_or(|a| a == w.class_atom)
                && class.is_none_or(|c| c.eq_ignore_ascii_case(&w.class_name))
                && title.is_none_or(|t| t.eq_ignore_ascii_case(&w.title)))
            .map(|w| w.hwnd)
    }

    pub fn is_visible(&self, mut hwnd: u64) -> bool {
        // The parent of a WS_CHILD controls visibility. A popup's owner
        // does not form a parent chain. Bound traversal for malformed trees.
        for _ in 0..self.windows.len() {
            let Some(w) = self.get(hwnd) else { return false };
            if !w.visible() || w.parent == (-3i64) as u64 { return false; }
            if w.style & 0x4000_0000 == 0 || w.parent == 0 { return true; }
            hwnd = w.parent;
        }
        false
    }

    pub fn screen_rect(&self, hwnd: u64) -> Option<WinRect> {
        let w = self.get(hwnd)?;
        let (mut x, mut y) = (w.x, w.y);
        let mut current = w;
        let mut depth = 0;
        while current.style & 0x4000_0000 != 0 && current.parent != 0 {
            depth += 1;
            if depth > self.windows.len() { return None; }
            current = self.get(current.parent)?;
            let inset = current.frame();
            x = x.checked_add(current.x)?.checked_sub(inset.left)?;
            y = y.checked_add(current.y)?.checked_sub(inset.top)?;
        }
        Some(WinRect { left: x, top: y, right: x.checked_add(w.width.try_into().ok()?)?,
            bottom: y.checked_add(w.height.try_into().ok()?)? })
    }

    pub fn pointer_position(&self, hwnd: u64, x: i32, y: i32) -> WinPoint {
        let origin = self.translation(hwnd, 0).unwrap_or_default();
        WinPoint { x: origin.x.saturating_add(x), y: origin.y.saturating_add(y) }
    }

    pub fn translation(&self, from: u64, to: u64) -> Option<WinPoint> {
        let origin = |hwnd| {
            if hwnd == 0 || hwnd == DESKTOP_WINDOW { return Some(WinPoint::default()); }
            let r = self.screen_rect(hwnd)?;
            let frame = self.get(hwnd)?.frame();
            Some(WinPoint { x: r.left.checked_sub(frame.left)?, y: r.top.checked_sub(frame.top)? })
        };
        let (src, dst) = (origin(from)?, origin(to)?);
        Some(WinPoint { x: src.x.checked_sub(dst.x)?, y: src.y.checked_sub(dst.y)? })
    }
}

impl WindowState {
    pub fn visible(&self) -> bool {
        self.style & 0x1000_0000 != 0
    }

    pub fn set_visible(&mut self, visible: bool) -> bool {
        let old = self.visible();
        if visible { self.style |= 0x1000_0000 } else { self.style &= !0x1000_0000 }
        old
    }

    pub fn borderless_fullscreen(&self, output: (u32, u32)) -> bool {
        self.visible() && self.style & 0xc000_0000 == 0x8000_0000
            && self.style & 0x00c0_0000 != 0x00c0_0000
            && (self.x, self.y) == (0, 0)
            && (self.width, self.height) == output
    }

    fn search_parent(&self) -> u64 {
        // The owner of a popup is not its parent for FindWindowEx/EnumWindows.
        if self.style & 0x4000_0000 != 0 || self.parent == (-3i64) as u64 { self.parent } else { 0 }
    }

    pub fn uses_client_decorations(&self) -> bool {
        if self.style & 0x4000_0000 != 0 {
            return false;
        }
        if self.nc_probed {
            self.client_decorated
        } else {
            self.client_decorated
                || self.dwm_extended
                || self.style & 0x00C0_0000 != 0x00C0_0000
        }
    }

    pub fn default_frame(&self, dpi: u32) -> WinRect {
        adjust_rect(WinRect::default(), self.style, self.has_menu, self.ex_style, dpi).unwrap()
    }

    pub fn apply_nc_calcsize(&mut self, proposed: WinRect, returned: WinRect) {
        let left_in = (returned.left - proposed.left).max(0);
        let top_in = (returned.top - proposed.top).max(0);
        let right_in = (proposed.right - returned.right).max(0);
        let bottom_in = (proposed.bottom - returned.bottom).max(0);
        self.nc_frame = Some(WinRect {
            left: -left_in,
            top: -top_in,
            right: right_in,
            bottom: bottom_in,
        });
        self.nc_probed = true;
        self.client_decorated = top_in == 0;
    }

    fn frame(&self) -> WinRect {
        if let Some(frame) = self.nc_frame {
            frame
        } else if self.uses_client_decorations() {
            WinRect::default()
        } else {
            self.default_frame(96)
        }
    }
    pub fn client_rect(&self) -> WinRect {
        let frame = self.frame();
        WinRect {
            left: 0, top: 0,
            right: (self.width as i32).saturating_sub(frame.right - frame.left).max(0),
            bottom: (self.height as i32).saturating_sub(frame.bottom - frame.top).max(0),
        }
    }
}

#[test]
fn nested_window_coordinates_agree_with_dpi_and_nonclient_insets() {
    let mut wm = WindowManager::new();
    let client = WinRect { left: 0, top: 0, right: 200, bottom: 120 };
    let style = 0xc40000;
    let r = adjust_rect(client, style, true, 0, 96).unwrap();
    let parent = wm.create_window(1, "#32770", "dialog", -20, 45, (r.right-r.left) as u32,
        (r.bottom-r.top) as u32, style, 0, 0).unwrap();
    wm.get_mut(parent).unwrap().has_menu = true;
    assert_eq!(wm.get(parent).unwrap().client_rect(), client);
    assert!(!wm.get(parent).unwrap().uses_client_decorations());
    let child = wm.create_window(1, "EDIT", "", 4, 5, 80, 14, 0x40000000, 0, 0).unwrap();
    wm.get_mut(child).unwrap().parent = parent;
    assert_eq!(wm.find(0,0,Some(1234),None,None),None);
    assert_eq!(wm.find(0,0,None,Some("#32770"),Some("DIALOG")),Some(parent));
    assert_eq!(wm.find(parent,0,None,Some("Edit"),None),Some(child));
    assert_eq!(wm.find(parent,child,None,None,None),None);
    assert_eq!(wm.top_level().collect::<Vec<_>>(),[parent]);
    assert_eq!(wm.translation(child, parent), Some(WinPoint{x:4, y:5}));
    let screen = wm.screen_rect(child).unwrap();
    assert_eq!(screen.left, -20 - r.left + 4);
    assert_eq!(screen.top, 45 - r.top + 5);
    assert_eq!(wm.pointer_position(child, 5, 6), WinPoint{x:screen.left+5,y:screen.top+6});
    assert_eq!(wm.translation(0, child), Some(WinPoint{x:-screen.left, y:-screen.top}));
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
    let singleton = wm
        .create_window(106, ClassId::Atom(atom), "C:\\Steam\\htmlcache", 0, 0, 0, 0, 0, 0, 0)
        .unwrap();
    let hwnd_message = (-3i64) as u64;
    wm.get_mut(singleton).unwrap().parent = hwnd_message;
    wm.set_owner_tid(singleton, 1113);
    let orphan = wm
        .create_window(106, ClassId::Atom(atom), "orphan", 0, 0, 10, 10, 0, 0, 0)
        .unwrap();
    assert_eq!(
        wm.find(hwnd_message, 0, None, Some("Chrome_MessageWindow"), Some("C:\\Steam\\htmlcache")),
        Some(singleton)
    );
    for hwnd in wm.thread_windows(1113) {
        wm.destroy_window(hwnd);
    }
    wm.retire_queue(1113);
    assert_eq!(
        wm.find(hwnd_message, 0, None, Some("Chrome_MessageWindow"), Some("C:\\Steam\\htmlcache")),
        None
    );
    assert_eq!(wm.process_windows(106), [orphan]);
    for hwnd in wm.process_windows(106) {
        wm.destroy_window(hwnd);
    }
    wm.retire_process_classes(106);
    assert!(wm.process_windows(106).is_empty());
    assert!(wm.class_by_name(106, "Chrome_MessageWindow").is_none());
}
