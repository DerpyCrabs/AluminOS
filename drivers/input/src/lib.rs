#![no_std]
#![deny(unsafe_code)]
//! Native input boundary. No device protocol numbers, evdev ABI or text composition.

mod ic_ffi;
pub mod ps2;
pub mod i2c_hid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Physical key's unshifted US label. This is not composed text.
    Us(char),
    Escape,
    Backspace,
    Tab,
    Enter,
    LeftShift,
    RightShift,
    LeftControl,
    RightControl,
    LeftAlt,
    RightAlt,
    LeftMeta,
    RightMeta,
    CapsLock,
    NumLock,
    ScrollLock,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Function(u8),
    Media(MediaKey),
    Power,
    Sleep,
    Wake,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    NextTrack,
    PreviousTrack,
    FastForward,
    PlayPause,
    Stop,
    BrightnessUp,
    BrightnessDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
    Repeat,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
    Back,
    Forward,
    Contact,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Key {
        key: Key,
        state: KeyState,
    },
    Button {
        button: Button,
        pressed: bool,
    },
    /// Clamped normalized coordinate: 0 is minimum, 65535 maximum.
    Absolute {
        axis: Axis,
        position: u16,
    },
    /// Signed device motion counts, independent of cursor position or display bounds.
    Relative { axis: Axis, delta: i32 },
    /// Discrete wheel steps; positive moves content viewport right/down.
    Scroll { axis: Axis, steps: i32 },
    /// Continuous scroll distance in 120ths of a discrete wheel step.
    ScrollPrecise { axis: Axis, units: i32 },
    /// Digitizer state accompanying the position in the same batch. Pressure
    /// is normalized to 0..65535; zero means no contact.
    Pen { pressure: u16, eraser: bool },
    /// A batch was lost. Consumer must release its held keys/buttons and discard
    /// partial pointer state; this is not a fabricated physical release event.
    Resynchronize,
}
// Key codes are physical US labels or a tagged named, function or media key.
fn codec_key(code: u16) -> Option<Key> {
    Some(match code {
        0x20..=0x7e => Key::Us(char::from(code as u8)),
        0x101 => Key::Escape,
        0x102 => Key::Backspace,
        0x103 => Key::Tab,
        0x104 => Key::Enter,
        0x105 => Key::LeftShift,
        0x106 => Key::RightShift,
        0x107 => Key::LeftControl,
        0x108 => Key::RightControl,
        0x109 => Key::LeftAlt,
        0x10a => Key::RightAlt,
        0x10b => Key::LeftMeta,
        0x10c => Key::RightMeta,
        0x10d => Key::CapsLock,
        0x10e => Key::NumLock,
        0x10f => Key::ScrollLock,
        0x110 => Key::Up,
        0x111 => Key::Down,
        0x112 => Key::Left,
        0x113 => Key::Right,
        0x114 => Key::Home,
        0x115 => Key::End,
        0x116 => Key::PageUp,
        0x117 => Key::PageDown,
        0x118 => Key::Insert,
        0x119 => Key::Delete,
        0x11c => Key::Power,
        0x11d => Key::Sleep,
        0x11e => Key::Wake,
        0x201..=0x218 => Key::Function((code - 0x200) as u8),
        0x300 => Key::Media(MediaKey::VolumeUp),
        0x301 => Key::Media(MediaKey::VolumeDown),
        0x302 => Key::Media(MediaKey::Mute),
        0x303 => Key::Media(MediaKey::NextTrack),
        0x304 => Key::Media(MediaKey::PreviousTrack),
        0x305 => Key::Media(MediaKey::FastForward),
        0x306 => Key::Media(MediaKey::PlayPause),
        0x307 => Key::Media(MediaKey::Stop),
        0x308 => Key::Media(MediaKey::BrightnessUp),
        0x309 => Key::Media(MediaKey::BrightnessDown),
        _ => return None,
    })
}

impl Event {
    fn from_codec(ic_ffi::IcEvent { kind, code, value }: ic_ffi::IcEvent) -> Option<Self> {
        Some(match kind {
            1 => Self::Key {
                key: codec_key(code)?,
                state: match value {
                    0 => KeyState::Pressed,
                    1 => KeyState::Released,
                    2 => KeyState::Repeat,
                    _ => return None,
                },
            },
            2 => Self::Button {
                button: match code {
                    0 => Button::Primary,
                    1 => Button::Secondary,
                    2 => Button::Middle,
                    3 => Button::Back,
                    4 => Button::Forward,
                    5 => Button::Contact,
                    _ => return None,
                },
                pressed: value != 0,
            },
            3..=6 => {
                let axis = match code {
                    0 => Axis::X,
                    1 => Axis::Y,
                    _ => return None,
                };
                match kind {
                    3 => Self::Absolute { axis, position: value.try_into().ok()? },
                    4 => Self::Relative { axis, delta: value },
                    5 => Self::Scroll { axis, steps: value },
                    _ => Self::ScrollPrecise { axis, units: value },
                }
            }
            _ => return None,
        })
    }
}

fn pointer_batch(out: &mut [Event], decode: impl FnOnce(&mut [ic_ffi::IcEvent]) -> usize) -> usize {
    // At most five button edges, two motion axes and a wheel step.
    let mut events = [ic_ffi::IcEvent::default(); 8];
    let capacity = out.len().min(events.len());
    let count = decode(&mut events[..capacity]);
    for (dst, &event) in out.iter_mut().zip(&events[..count]) {
        *dst = Event::from_codec(event).unwrap_or(Event::Resynchronize);
    }
    count
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub keyboard: bool,
    pub absolute_pointer: bool,
    pub relative_pointer: bool,
}
impl Capabilities {
    fn bits(self) -> u8 {
        u8::from(self.keyboard)
            | (u8::from(self.absolute_pointer) << 1)
            | (u8::from(self.relative_pointer) << 2)
    }

    pub fn union(self, other: Self) -> Self {
        let bits = ic_ffi::ic_capabilities(self.bits(), other.bits());
        Self {
            keyboard: bits & 1 != 0,
            absolute_pointer: bits & 2 != 0,
            relative_pointer: bits & 4 != 0,
        }
    }

    pub fn desktop_ready(self) -> bool {
        ic_ffi::ic_capabilities(self.bits(), 0) & 8 != 0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Device,
    Protocol,
    Unsupported,
    Busy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Led {
    NumLock,
    CapsLock,
    ScrollLock,
}
/// Called synchronously only for complete device updates terminated by SYN_REPORT.
/// The slice is CPU-owned and valid only during the callback. Do not reenter source.
pub trait InputSink {
    fn batch(&mut self, events: &[Event]);
    /// Monotonic timestamp when the device owner observed this input.
    fn batch_at(&mut self, events: &[Event], _observed_ns: u64) { self.batch(events); }
}
pub trait InputSource {
    fn capabilities(&self) -> Capabilities;
    /// Bounded work, measured in device events, including ignored events.
    fn poll(&mut self, budget: usize, sink: &mut dyn InputSink) -> Result<usize, Error>;
    fn set_led(&mut self, led: Led, enabled: bool) -> Result<(), Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_requires_keyboard_and_either_pointer() {
        let caps = |bits: u8| Capabilities {
            keyboard: bits & 1 != 0,
            absolute_pointer: bits & 2 != 0,
            relative_pointer: bits & 4 != 0,
        };
        for a in 0..8 {
            for b in 0..8 {
                let combined = caps(a).union(caps(b));
                assert_eq!(combined, caps(a | b));
                assert_eq!(combined.desktop_ready(), matches!(a | b, 3 | 5 | 7));
            }
        }
    }
}
