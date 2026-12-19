use super::{release_right, retain_right};
use crate::{
    browser_input::{Command, Dispatch},
    desktop_window as desktop,
    linux_vulkan as vk,
    native_window::Geometry,
};
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};
use aluminos_desktop::{
    native_abi_ffi::{nsa_output, nsa_runtime},
    wayland_ffi::*,
};
use aluminos_input::{Key, KeyState, MediaKey};
use aluminos_linux::{
    abi::*,
    derpl_ffi::{fd_io::*, net_sockets::*},
};
use aluminos_scene::Rect;

pub(super) const ADDRESS: &[u8] = b"\x01\0/run/user/0/wayland-0\0";
const KEYMAP: &[u8] = b"xkb_keymap { xkb_keycodes { include \"evdev+aliases(qwerty)\" }; xkb_types { include \"complete\" }; xkb_compatibility { include \"complete\" }; xkb_symbols { include \"pc+us+inet(evdev)\" }; };\0";
const KEY: i32 = i32::MAX;
static SERVER: spin::Mutex<Option<Server>> = spin::Mutex::new(None);

pub(super) fn environment(env: &mut Vec<String>) {
    env.retain(|s| !s.starts_with("WAYLAND_DISPLAY=") && !s.starts_with("XDG_RUNTIME_DIR="));
    env.push(String::from("WAYLAND_DISPLAY=wayland-0"));
    env.push(String::from("XDG_RUNTIME_DIR=/run/user/0"));
}

const ACTIVATED: u32 = 8;
// Keep close requests out of the SDL consumer's queue. The desktop can post
// one while a Linux worker holds SERVER during a frame upload.
static WINDOWS: spin::Mutex<BTreeMap<u64, bool>> = spin::Mutex::new(BTreeMap::new());
static DESKTOP_SESSION: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub(crate) fn handles_window(id: u64) -> bool {
    WINDOWS.lock().contains_key(&id)
}

pub(crate) fn request_close(id: u64) -> bool {
    let mut windows = WINDOWS.lock();
    let Some(pending) = windows.get_mut(&id) else {
        return false;
    };
    *pending = true;
    true
}

pub(crate) fn take_close(id: u64) -> Option<bool> {
    WINDOWS.lock().get_mut(&id).map(core::mem::take)
}

struct Window {
    id: u64,
    surface: u32,
    width: u32,
    height: u32,
    flags: u32,
}

impl Window {
    fn close(self) {
        WINDOWS.lock().remove(&self.id);
        desktop::close(self.id);
    }

    fn configure(&self, handle: u64) {
        wls_configure(handle, self.surface, self.width, self.height, self.flags);
    }
}

#[derive(Default)]
struct Seat {
    keyboard: u64,
    pointer: u64,
    pressed: Vec<u64>,
    depressed: u32,
    locked: u32,
}

fn evdev(key: Key) -> Option<u32> {
    use Key::*;
    Some(match key {
        Us(' ') => 57,
        Us('`') => 41,
        Us('\\') => 43,
        Us(c) => {
            let label = c.to_ascii_lowercase();
            return [
                ("1234567890-=", 2),
                ("qwertyuiop[]", 16),
                ("asdfghjkl;'", 30),
                ("zxcvbnm,./", 44),
            ]
            .into_iter()
            .find_map(|(row, start)| row.find(label).map(|i| start + i as u32));
        }
        Escape => 1,
        Backspace => 14,
        Tab => 15,
        Enter => 28,
        LeftControl => 29,
        LeftShift => 42,
        RightShift => 54,
        LeftAlt => 56,
        CapsLock => 58,
        Function(n @ 1..=10) => 58 + u32::from(n),
        Function(n @ 11..=12) => 76 + u32::from(n),
        Function(n @ 13..=24) => 170 + u32::from(n),
        Function(_) => return None,
        NumLock => 69,
        ScrollLock => 70,
        RightControl => 97,
        RightAlt => 100,
        Home => 102,
        Up => 103,
        PageUp => 104,
        Left => 105,
        Right => 106,
        End => 107,
        Down => 108,
        PageDown => 109,
        Insert => 110,
        Delete => 111,
        Power => 116,
        LeftMeta => 125,
        RightMeta => 126,
        Sleep => 142,
        Wake => 143,
        Media(m) => match m {
            MediaKey::Mute => 113,
            MediaKey::VolumeDown => 114,
            MediaKey::VolumeUp => 115,
            MediaKey::NextTrack => 163,
            MediaKey::PlayPause => 164,
            MediaKey::PreviousTrack => 165,
            MediaKey::Stop => 166,
            MediaKey::FastForward => 208,
            MediaKey::BrightnessDown => 224,
            MediaKey::BrightnessUp => 225,
        },
    })
}

impl Seat {
    fn key(&mut self, h: u64, time: u32, key: Key, state: KeyState, modifiers: u32) {
        let Some(code) = evdev(key) else { return };
        // wl_keyboard.repeat_info delegates repeat to the client.
        if state == KeyState::Repeat {
            return;
        }
        let down = state == KeyState::Pressed;
        let found = self.pressed.iter().position(|&k| k == u64::from(code));
        match (down, found) {
            (true, None) => self.pressed.push(u64::from(code)),
            (false, Some(i)) => {
                self.pressed.swap_remove(i);
            }
            _ => return,
        }
        if self.keyboard != 0 {
            wls_key(h, time, code, u32::from(down));
        }
        // Shift, Control and Mod1 match the seat bits. Super uses Mod4.
        let depressed = (modifiers & 13) | ((modifiers & 16) << 2);
        let mut locked = (modifiers & 2) | (self.locked & 16);
        if key == Key::NumLock && down {
            locked ^= 16;
        }
        if (depressed, locked) != (self.depressed, self.locked) {
            self.depressed = depressed;
            self.locked = locked;
            if self.keyboard != 0 {
                wls_modifiers(h, depressed, 0, locked, 0);
            }
        }
    }

    fn route(&mut self, h: u64, w: &mut Window, command: Command, time: u32) -> Dispatch {
        let surface = w.surface;
        match command {
            Command::ViewFocus { active, .. } => {
                if active {
                    if wls_focus(h, surface, &self.pressed) == 0 {
                        return Dispatch::Rejected(3);
                    }
                    self.keyboard = w.id;
                    if self.depressed != 0 || self.locked != 0 {
                        wls_modifiers(h, self.depressed, 0, self.locked, 0);
                    }
                    w.flags |= ACTIVATED;
                } else {
                    if self.keyboard == w.id {
                        wls_focus(h, 0, &self.pressed);
                        self.keyboard = 0;
                    }
                    w.flags &= !ACTIVATED;
                }
                w.configure(h);
            }
            Command::ViewResize { width, height, .. } => {
                w.width = width;
                w.height = height;
                w.configure(h);
            }
            Command::ViewKey {
                key,
                state,
                modifiers,
                ..
            } if self.keyboard == w.id || state == KeyState::Released => {
                self.key(h, time, key, state, modifiers);
            }
            Command::ViewPointer { kind: 3, .. } if self.pointer == w.id => {
                wls_pointer(h, 1, surface, time, 0, 0);
                self.pointer = 0;
            }
            Command::ViewPointer {
                kind: kind @ (0..=2 | 4 | 6),
                x,
                y,
                button,
                dx,
                dy,
                ..
            } => {
                let x = x.saturating_mul(256) as u32;
                let y = y.saturating_mul(256) as u32;
                if self.pointer != w.id {
                    if wls_pointer(h, 0, surface, time, x, y) == 0 {
                        return Dispatch::Rejected(3);
                    }
                    self.pointer = w.id;
                }
                match kind {
                    0 | 1 => {
                        if !matches!(button, 1 | 2 | 4 | 8 | 16) {
                            return Dispatch::Rejected(3);
                        }
                        let code = 0x110 + button.trailing_zeros();
                        wls_pointer(h, 3, surface, time, code, u32::from(kind == 0));
                    }
                    2 => {
                        wls_pointer(h, 2, surface, time, x, y);
                    }
                    _ => {
                        // One detent is 120 input units and ten logical pixels.
                        for (axis, delta) in [(0, dy), (1, dx)] {
                            if delta != 0 {
                                let distance = (i64::from(delta) * 2560 / 120)
                                    .clamp(i32::MIN as i64, i32::MAX as i64);
                                wls_pointer(h, 4, surface, time, axis, distance as u32);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Dispatch::Completed
    }
}

pub(crate) fn route_command(id: u64, command: Command, time: u32) -> Dispatch {
    let Some(mut slot) = SERVER.try_lock() else {
        return Dispatch::Busy;
    };
    let Some(s) = slot.as_mut() else {
        return Dispatch::Completed;
    };
    // The router can send a modifier release to the window that received
    // its press. A newly focused client already has that key in its enter.
    let target = match command {
        Command::ViewKey {
            state: KeyState::Released,
            ..
        } if s.seat.keyboard != 0 => s.seat.keyboard,
        _ => id,
    };
    let Some((handle, window)) = s.clients.iter_mut().find_map(|c| {
        let h = c.handle;
        c.windows
            .values_mut()
            .find(|w| w.id == target)
            .map(|w| (h, w))
    }) else {
        return Dispatch::Completed;
    };
    if matches!(command, Command::ViewFocus { active: true, .. }) {
        s.clipboard.publish(s.id);
    }
    let result = s.seat.route(handle, window, command, time);
    if matches!(command, Command::ViewFocus { active: false, .. }) && s.seat.keyboard == 0 {
        s.clipboard.receive(s.id, &mut s.bytes);
    }
    // Focus and enter can also queue leave events on a different connection.
    let wake = s.flush();
    drop(slot);
    if wake {
        super::wake_socket_waiters();
    }
    result
}

// The desktop participates as a wl_data_device. It only requests text while
// the desktop has focus and uses the same pipe ownership rules as applications.
const TEXT: &[u8] = b"text/plain;charset=utf-8";
const PLAIN: &[u8] = b"text/plain";
struct DataDevice(u64);

impl DataDevice {
    fn request(
        &self,
        id: u32,
        op: u32,
        args: &[u32],
        text: Option<&[u8]>,
        tail: &[u32],
        rights: &[u64],
    ) -> bool {
        let mut bytes = Vec::new();
        for word in [id, op].iter().chain(args) {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        if let Some(text) = text {
            bytes.extend_from_slice(&((text.len() + 1) as u32).to_le_bytes());
            bytes.extend_from_slice(text);
            bytes.push(0);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        for word in tail {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let len = bytes.len() as u16;
        bytes[6..8].copy_from_slice(&len.to_le_bytes());
        wls_feed(self.0, &bytes, rights) != 0
    }

    fn focused(server: u64) -> Option<(Self, u32)> {
        let device = Self(wls_connect(server));
        if device.0 == 0
            || !device.request(1, 1, &[2], None, &[], &[])
            || !device.request(2, 0, &[1], Some(b"wl_compositor"), &[1, 3], &[])
            || !device.request(2, 0, &[4], Some(b"wl_seat"), &[1, 4], &[])
            || !device.request(2, 0, &[8], Some(b"wl_data_device_manager"), &[1, 5], &[])
            || !device.request(3, 0, &[6], None, &[], &[])
            || !device.request(5, 1, &[7, 4], None, &[], &[])
        {
            return None;
        }
        let serial = wls_focus(device.0, 6, &[]);
        (serial != 0).then_some((device, serial))
    }
}

impl Drop for DataDevice {
    fn drop(&mut self) {
        disconnect(self.0);
    }
}

fn disconnect(handle: u64) {
    let count = wls_disconnect(handle, &mut []);
    if count != 0 && count != usize::MAX {
        let mut ids = vec![0; count];
        wls_disconnect(handle, &mut ids);
        for id in ids {
            release_right(id);
        }
    }
}

#[derive(Default)]
struct Clipboard {
    revision: u64,
    source: Option<(DataDevice, Arc<str>)>,
    writes: Vec<(super::Right, Arc<str>, usize)>,
    read: Option<(i32, Vec<u8>)>,
}

impl Clipboard {
    fn publish(&mut self, server: u64) -> bool {
        let revision = desktop::clipboard_revision();
        if self.revision == revision {
            return false;
        }
        let Some((device, serial)) = DataDevice::focused(server) else {
            return false;
        };
        let text = desktop::clipboard_get();
        let source = if text.is_some() {
            device.request(5, 0, &[8], None, &[], &[]);
            for mime in [TEXT, PLAIN] {
                device.request(8, 0, &[], Some(mime), &[], &[]);
            }
            8
        } else {
            0
        };
        device.request(7, 1, &[source, serial], None, &[], &[]);
        wls_focus(device.0, 0, &[]);
        if !wls_failed(device.0) {
            self.revision = revision;
            self.source = text.map(|s| (device, Arc::from(s)));
            if let Some((number, _)) = self.read.take() {
                lfd_close(KEY, number);
            }
        }
        true
    }

    fn receive(&mut self, server: u64, bytes: &mut [u8]) {
        if self.source.is_some() || self.revision != desktop::clipboard_revision() {
            return;
        }
        let Some((device, _)) = DataDevice::focused(server) else {
            return;
        };
        if let Some((number, _)) = self.read.take() {
            lfd_close(KEY, number);
        }
        let mut selected = None;
        loop {
            let n = wls_read(device.0, bytes, &mut [0; 2]);
            if n < 12 || n > bytes.len() {
                break;
            }
            let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            if id == 7 && bytes[4..6] == 5u16.to_le_bytes() && bytes[8..12] == [0; 4] {
                if desktop::clipboard_get().is_some() {
                    self.revision = desktop::clipboard_set_if_current(self.revision, None);
                }
                return;
            }
            if id < 0xff000000 {
                continue;
            }
            let mime = bytes[12..n].split(|b| *b == 0).next().unwrap_or_default();
            if mime == TEXT {
                selected = Some((id, TEXT));
                break;
            }
            if mime == PLAIN {
                selected = Some((id, PLAIN));
            }
        }
        let Some((offer, mime)) = selected else {
            return;
        };
        let mut pipe = [0; 2];
        if lfd_pipe2(KEY, 0, 65536, &mut pipe) != 0 {
            return;
        }
        let [read, write] = pipe.map(|number| number as i32);
        let right = retain_right(KEY, write);
        lfd_close(KEY, write);
        if let Ok(id) = right {
            if device.request(offer, 1, &[], Some(mime), &[], &[id, 0]) {
                self.read = Some((read, Vec::new()));
                return;
            }
            release_right(id);
        }
        lfd_close(KEY, read);
    }

    fn drive(&mut self, bytes: &mut [u8]) -> bool {
        let mut wake = false;
        if let Some((device, text)) = &self.source {
            let mut right = [0; 2];
            loop {
                let n = wls_read(device.0, bytes, &mut right);
                if n == 0 || n > bytes.len() {
                    break;
                }
                if right[1] != 0 {
                    self.writes.push((super::Right(right[0]), text.clone(), 0));
                } else if bytes[..4] == 8u32.to_le_bytes() && bytes[4..6] == 2u16.to_le_bytes() {
                    self.source = None;
                    break;
                }
            }
        }
        self.writes.retain_mut(|(right, text, offset)| {
            let n = lfd_write(right.0 as i32, 0, -1, &text.as_bytes()[*offset..]);
            if n == EAGAIN || n == -512 {
                return true;
            }
            wake = true;
            if n <= 0 {
                return false;
            }
            *offset += n as usize;
            *offset < text.len()
        });
        if let Some((number, data)) = &mut self.read {
            loop {
                let n = lfd_read(KEY, *number, -1, 0, &[], bytes);
                if n == EAGAIN || n == -512 {
                    break;
                }
                wake = true;
                if n > 0
                    && data.len() + n as usize <= 16 * 1024 * 1024
                    && data.try_reserve(n as usize).is_ok()
                {
                    data.extend_from_slice(&bytes[..n as usize]);
                    continue;
                }
                lfd_close(KEY, *number);
                if n == 0
                    && let Ok(text) = String::from_utf8(core::mem::take(data))
                {
                    self.revision = desktop::clipboard_set_if_current(self.revision, Some(text));
                }
                self.read = None;
                break;
            }
        }
        wake
    }
}

struct Server {
    formats: u64,
    clipboard: Clipboard,
    seat: Seat,
    output: (u32, u32),
    id: u64,
    listener: u64,
    clients: Vec<Client>,
    bytes: Vec<u8>,
}

pub(super) fn start() -> Result<(), i64> {
    let mut slot = SERVER.lock();
    if slot.is_some() {
        return Ok(());
    }
    let who = Cred {
        pid: 1,
        ..Default::default()
    };
    let socket = lns_socket(AF_UNIX, SOCK_STREAM | O_NONBLOCK, 0, who);
    if socket < 0 {
        return Err(socket);
    }
    let listener = socket as u64;
    let rc = lns_bind(listener, ADDRESS);
    if rc < 0 {
        lns_close(listener);
        return Err(rc);
    }
    let mut server = Server {
        formats: 0,
        id: 0,
        seat: Seat::default(),
        clipboard: Clipboard::default(),
        output: (0, 0),
        listener,
        clients: Vec::new(),
        bytes: Vec::new(),
    };
    if lns_listen(listener, 64, who) < 0 || lfd_create(KEY, 3, false) < 0 {
        return Err(EIO);
    }
    if lfd_memfd_create(KEY, 2) != 0
        || lfd_write(KEY, 0, 0, KEYMAP) != KEYMAP.len() as i64
        || lfd_fcntl(KEY, 0, 1033, 15) != 0
    {
        return Err(ENOMEM);
    }
    let bounds = nsa_output(0).bounds;
    let (width, height) = if bounds.width == 0 || bounds.height == 0 {
        (1024, 768)
    } else {
        (bounds.width, bounds.height)
    };
    server.output = (width, height);
    server.id = wls_create(width, height, 1, KEY as u64, KEYMAP.len() as u32);
    if server.id == 0 {
        return Err(ENOMEM);
    }
    if !DESKTOP_SESSION.load(core::sync::atomic::Ordering::Acquire) && vk::start_desktop() {
        DESKTOP_SESSION.store(true, core::sync::atomic::Ordering::Release);
    }
    if vk::gpu_ready() {
        let mut table = [0; 48];
        for (row, format) in table.chunks_exact_mut(16).zip([vk::XR, vk::AR, vk::YUV]) {
            row[..4].copy_from_slice(&format.to_le_bytes());
        }
        let number = lfd_memfd_create(KEY, 2) as i32;
        if number < 0 || lfd_write(KEY, number, 0, &table) != 48 || lfd_fcntl(KEY, number, 1033, 15) != 0 {
            return Err(ENOMEM);
        }
        server.formats = retain_right(KEY, number)?;
        lfd_close(KEY, number);
        if !wls_dmabuf_enable(server.id, (226 << 8) | 128, server.formats, 48, 3) {
            return Err(EIO);
        }
    }
    *slot = Some(server);
    Ok(())
}

pub(super) fn stop() {
    SERVER.lock().take();
    vk::finish_session();
    if DESKTOP_SESSION.swap(false, core::sync::atomic::Ordering::AcqRel) {
        vk::stop_desktop();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.clients.clear();
        self.clipboard = Clipboard::default();
        if self.id != 0 {
            wls_destroy(self.id, &mut []);
        }
        if self.formats != 0 { release_right(self.formats); }
        lfd_exit(KEY);
        lns_close(self.listener);
        lns_unlink(ADDRESS);
    }
}

pub(super) fn active() -> bool {
    SERVER.try_lock().is_none_or(|slot| {
        slot.as_ref().is_some_and(|s| !s.clients.is_empty())
    })
}

pub(super) fn pump(time: u32) {
    pump_from_desktop(time);
}

// A pipe can fill between desktop ticks. Move the next chunk before the
// application blocks on another read or write.
pub(super) fn pump_clipboard() {
    let Some(mut slot) = SERVER.try_lock() else {
        return;
    };
    let Some(s) = slot.as_mut() else { return };
    if s.clipboard.read.is_none() && s.clipboard.writes.is_empty() {
        return;
    }
    let wake = s.clipboard.drive(&mut s.bytes);
    drop(slot);
    if wake {
        super::wake_socket_waiters();
    }
}

pub(crate) fn pump_from_desktop(time: u32) {
    if let Some(slot) = SERVER.try_lock() {
        pump_locked(slot, time);
    }
}

fn pump_locked(mut slot: spin::MutexGuard<'_, Option<Server>>, time: u32) {
    let Some(s) = slot.as_mut() else { return };
    let b = nsa_output(0).bounds;
    if s.output != (b.width, b.height)
        && b.width != 0
        && b.height != 0
        && wls_output(s.id, b.width, b.height, 1)
    {
        s.output = (b.width, b.height);
    }
    loop {
        let socket = lns_accept4(s.listener, O_NONBLOCK);
        if socket < 0 {
            break;
        }
        let handle = wls_connect(s.id);
        if handle == 0 {
            lns_close(socket as u64);
            continue;
        }
        s.clients.push(Client {
            handle,
            progress: false,
            socket: socket as u64,
            windows: BTreeMap::new(),
            pools: Vec::new(),
            pending: Vec::new(),
            right: [0; 2],
        });
    }
    if !s.clients.is_empty() {
        s.bytes.resize(65536, 0);
        if s.seat.keyboard != 0 && s.clipboard.publish(s.id) {
            for c in &s.clients {
                if let Some(w) = c.windows.values().find(|w| w.id == s.seat.keyboard) {
                    wls_focus(c.handle, w.surface, &s.seat.pressed);
                    wls_modifiers(c.handle, s.seat.depressed, 0, s.seat.locked, 0);
                    break;
                }
            }
        }
        let n = s.clients.len();
        s.clients
            .retain_mut(|c| c.drive(time, &mut s.bytes).is_ok());
        let wake = s.flush() || n != s.clients.len();
        drop(slot);
        if wake {
            super::wake_socket_waiters();
        }
    }
}

impl Server {
    fn flush(&mut self) -> bool {
        let mut wake = self.clipboard.drive(&mut self.bytes);
        self.clients.retain_mut(|c| {
            let ok = c.flush(&mut self.bytes).is_ok();
            wake |= core::mem::take(&mut c.progress) || !ok;
            ok
        });
        if self.seat.pointer != 0 && !handles_window(self.seat.pointer) {
            self.seat.pointer = 0;
        }
        if self.seat.keyboard != 0 && !handles_window(self.seat.keyboard) {
            self.seat.keyboard = 0;
            self.seat.pressed.clear();
            self.seat.depressed = 0;
        }
        wake
    }
}

struct Client {
    progress: bool,
    handle: u64,
    socket: u64,
    windows: BTreeMap<u64, Window>,
    pools: Vec<u64>,
    pending: Vec<u8>,
    right: [u64; 2],
}

impl Drop for Client {
    fn drop(&mut self) {
        for w in core::mem::take(&mut self.windows).into_values() {
            w.close();
        }
        if self.right[1] != 0 {
            release_right(self.right[0]);
        }
        disconnect(self.handle);
        lns_close(self.socket);
    }
}

fn extent(id: u64) -> Option<u64> {
    let open = super::QUEUED.lock().get(&id).cloned();
    if let Some(file) = open {
        return file.file_len().ok();
    }
    let mut stat = [0; 144];
    if lfd_fstat(id as i32, 0, 0, &mut stat) != 0 {
        return None;
    }
    Some(u64::from_le_bytes(stat[48..56].try_into().ok()?))
}

fn allocate(width: u32, height: u32) -> Result<Vec<u8>, ()> {
    let len = (width as usize * 4).checked_mul(height as usize).ok_or(())?;
    if len == 0 || len > 256 << 20 {return Err(());}
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| ())?;
    bytes.resize(len, 0);
    Ok(bytes)
}

impl Client {
    fn drive(&mut self, time: u32, bytes: &mut [u8]) -> Result<(), ()> {
        for w in self.windows.values() {
            if desktop::take_close(w.id) {
                wls_close(self.handle, w.surface);
            }
        }
        // Yield to other clients and desktop input even on a continuous stream.
        for _ in 0..16 {
            loop {
                let id = wls_reclaim(self.handle);
                if id == 0 {
                    break;
                }
                self.pools.retain(|&x| x != id);
                release_right(id);
            }
            if !self.flush(bytes)? {
                return Ok(());
            }
            if wls_failed(self.handle) {
                return Err(());
            }
            let mut ids = [0; 253];
            let mut control = [0; 1032];
            let r = lns_recvmsg(
                self.socket,
                0,
                bytes,
                &mut [],
                &mut control,
                &[0; 253],
                &mut ids,
            );
            if r.result == EAGAIN {
                return Ok(());
            }
            if r.result <= 0 {
                return Err(());
            }
            self.progress = true;
            for &id in &self.pools {
                if let Some(size) = extent(id) {
                    wls_extent(self.handle, id, size);
                }
            }
            let ids = &ids[..r.files];
            let mut rights = Vec::with_capacity(ids.len() * 2);
            for &id in ids {
                let mut info = [0; 6];
                if lfd_dmabuf_info(id as i32, 0, &mut info) == 0 {
                    rights.extend([id, info[1]]);
                    continue;
                }
                if lfd_info(id as i32, 0, &mut info) != 0 {
                    break;
                }
                match info[1] {
                    4 | 5 => rights.extend([id, 0]),
                    10 | 17 if info[2] as u32 & O_ACCMODE != O_WRONLY => {
                        let Some(size) = extent(id) else { break };
                        self.pools.push(id);
                        rights.extend([id, size]);
                    }
                    _ => break,
                }
            }
            if r.flags & 8 != 0
                || rights.len() != 2 * ids.len()
                || wls_feed(self.handle, &bytes[..r.result as usize], &rights) == 0
            {
                for &id in ids {
                    release_right(id);
                }
                return Err(());
            }
            let mut record = [0; 40];
            while wls_next(self.handle, 0, &mut record) != 0 {
                if !self.commit(&record, time)? && !wls_present(self.handle, record[0], time) {
                    return Err(());
                }
            }

        }
        Ok(())
    }

    fn flush(&mut self, bytes: &mut [u8]) -> Result<bool, ()> {
        loop {
            if self.pending.is_empty() {
                let n = wls_read(self.handle, bytes, &mut self.right);
                if n == 0 {
                    return Ok(true);
                }
                self.pending.extend_from_slice(bytes.get(..n).ok_or(())?);
            }
            let sent = if self.right[0] == 0 {
                lns_send(self.socket, &self.pending)
            } else {
                let id = retain_right(self.right[0] as i32, 0).map_err(|_| ())?;
                let mut control = [0; 24];
                control[0] = 20;
                control[8] = 1;
                control[12] = 1;
                let n = lns_sendmsg(self.socket, &self.pending, &[], &control, &[id]);
                if n <= 0 {
                    release_right(id);
                }
                n
            };
            if sent == EAGAIN {
                return Ok(false);
            }
            if sent <= 0 {
                return Err(());
            }
            if self.right[1] != 0 {
                release_right(self.right[0]);
            }
            self.progress = true;
            self.right = [0; 2];
            self.pending.drain(..sent as usize);
        }
    }

    fn commit(&mut self, r: &[u64; 40], time: u32) -> Result<bool, ()> {
        let key = r[2];
        if r[4] == 2 {
            if let Some(w) = self.windows.remove(&key) {
                w.close();
            }
            return Ok(false);
        }
        if let Some(w) = self.windows.get(&key) {
            let id = w.id;
            match r[4] {
                1 => desktop::unmap(id),
                5 => desktop::begin_move(id),
                8 => desktop::set_visible(id, false),
                0 if r[34] == 0 => desktop::unmap(id),
                _ => {}
            }
        }
        if r[4] != 0 || r[34] == 0 || !matches!(r[6], 1..=3) {
            return Ok(false);
        }
        let mut dma = [0; 18];
        let shared = wls_dmabuf(self.handle, r[0], &mut dma);
        let mut vp = [0; 8];
        let (width, height) = if shared && wls_viewport(self.handle, r[0], &mut vp) && vp[5] != 0 {
            (vp[6] as u32, vp[7] as u32)
        } else {
            (r[15] as u32, r[16] as u32)
        };
        let x = r[8] as i32;
        let y = r[9] as i32;
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        let id = if let Some(w) = self.windows.get_mut(&key) {
            if r[13] != 0 {
                (w.width, w.height) = (width, height);
            }
            w.flags = (r[32] as u32 & !ACTIVATED) | (w.flags & ACTIVATED);
            w.id
        } else {
            if r[13] == 0 {
                return Ok(false);
            }
            let id = desktop::register(
                nsa_runtime().owner,
                Geometry {
                    x,
                    y,
                    width,
                    height,
                },
                0,
            );
            if id == 0 {
                return Err(());
            }
            self.windows.insert(
                key,
                Window {
                    id,
                    surface: r[3] as u32,
                    width,
                    height,
                    flags: r[32] as u32,
                },
            );
            WINDOWS.lock().insert(id, false);
            id
        };
        if r[6] == 1 {
            let mut title = vec![0; r[37] as usize];
            if wls_label(self.handle, r[0], false, &mut title) == title.len() {
                desktop::set_title(id, String::from_utf8_lossy(&title).into_owned());
            }
            desktop::client_decorated(id, r[31] != 2);
            desktop::fullscreen(id, r[32] & 2 != 0);
        } else if let Some(parent) = self.windows.get(&r[7]) {
            desktop::set_subsurface(id, parent.id, rect, true);
        }
        if r[13] == 0 {
            return Ok(false);
        }
        let resizable = r[6] == 1 && r[27..31] == [0; 4];
        if shared {
            let mut info = [0; 11];
            if dma[4] != 0 || lfd_dmabuf_info(dma[6] as i32, 0, &mut info) != 0 {
                return Err(());
            }
            let (sw, sh, format) = (dma[0] as u32, dma[1] as u32, dma[2] as u32);
            desktop::set_visible(id, true);
            if !desktop::software_output() && vp[0] == 0 && dma[3] == 0
                && dma[7] == info[8] && dma[8] == info[6]
                && let Some(mut image) = vk::dmabuf_publish_image(info[0], sw, sh, format)
            {
                if !wls_drawn(self.handle, r[0], time) {
                    vk::discard(image);
                    return Err(());
                }
                vk::attach_ticket(&mut image, self.handle, r[0], time);
                desktop::publish_gpu_frame(id, rect, image);
                return Ok(true);
            }
            let mut pixels = allocate(sw, sh)?;
            if format == vk::YUV {
                let mut uv = [0; 3];
                if dma[5] != 2 || lfd_dmabuf_info(dma[9] as i32, 0, &mut uv) != 0 ||
                    !vk::read_nv12([info[0], dma[7], dma[8]], [uv[0], dma[10], dma[11]], sw, sh, &mut pixels) {
                    return Err(());
                }
            } else if !vk::dmabuf_read_pixels(info[0], sw, sh, dma[8], dma[7], &mut pixels) {
                return Err(());
            }
            if (sw, sh) != (width, height) || vp[0] != 0 || dma[3] & 1 != 0 {
                let mut scaled = allocate(width, height)?;
                let [x, y, w, h] = if vp[0] != 0 {
                    [vp[1], vp[2], vp[3], vp[4]].map(|v| v as u64)
                } else { [0, 0, u64::from(sw)*256, u64::from(sh)*256] };
                for (i, dst) in scaled.chunks_exact_mut(4).enumerate() {
                    let col = i as u64 % u64::from(width);
                    let row = i as u64 / u64::from(width);
                    let sx = (x + col*w/u64::from(width))/256;
                    let mut sy = (y + row*h/u64::from(height))/256;
                    if sx >= u64::from(sw) || sy >= u64::from(sh) {return Err(());}
                    if dma[3]&1 != 0 {sy = u64::from(sh)-1-sy;}
                    let at = (sy*u64::from(sw)+sx) as usize * 4;
                    dst.copy_from_slice(&pixels[at..at+4]);
                }
                pixels = scaled;
            }
            desktop::publish_software_frame(id, rect, pixels, resizable);
            return Ok(false);
        }
        let row = width as usize * 4;
        if !self.pools.contains(&r[13]) {return Err(());}
        let mut pixels = allocate(width, height)?;
        let len = pixels.len();
        let file = super::QUEUED.lock().get(&r[13]).cloned();
        let chunk = if r[17] == row as u64 { len } else { row };
        for (i, mut dst) in pixels.chunks_exact_mut(chunk).enumerate() {
            let mut off = r[14] + i as u64 * r[17];
            while !dst.is_empty() {
                let n = if let Some(file) = &file {
                    file.read_at(off, dst).map_err(|_| ())?
                } else {
                    usize::try_from(lfd_read(r[13] as i32, 0, off as i64, 0, &[], dst))
                        .map_err(|_| ())?
                };
                if n == 0 {
                    return Err(());
                }
                off += n as u64;
                dst = &mut dst[n..];
            }
        }
        desktop::set_visible(id, true);
        desktop::publish_software_frame(id, rect, pixels, resizable);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_tick_does_not_wait_on_a_client() {
        let _slot = SERVER.lock();
        pump_from_desktop(1);
        assert!(active());
        pump(2);
        assert_eq!(
            route_command(
                1,
                Command::ViewFocus {
                    window: None,
                    active: true
                },
                2
            ),
            Dispatch::Busy
        );
    }

    #[test]
    fn evdev_uses_physical_us_labels_and_extended_codes() {
        for (key, code) in [
            (Key::Us('0'), 11),
            (Key::Us('q'), 16),
            (Key::Us('a'), 30),
            (Key::Us('z'), 44),
            (Key::Us('/'), 53),
            (Key::RightControl, 97),
            (Key::LeftMeta, 125),
            (Key::Function(11), 87),
            (Key::Function(24), 194),
            (Key::Media(MediaKey::PlayPause), 164),
        ] {
            assert_eq!(evdev(key), Some(code));
        }
        assert_eq!(evdev(Key::Function(0)), None);
        assert_eq!(evdev(Key::Us('é')), None);
    }
}
