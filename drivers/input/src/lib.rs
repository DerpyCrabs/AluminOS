#![no_std]
#![forbid(unsafe_code)]
//! Native input boundary. No device protocol numbers, evdev ABI or text composition.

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub keyboard: bool,
    pub absolute_pointer: bool,
    pub relative_pointer: bool,
}
impl Capabilities {
    pub fn union(self,other:Self)->Self {Self{keyboard:self.keyboard||other.keyboard,absolute_pointer:self.absolute_pointer||other.absolute_pointer,relative_pointer:self.relative_pointer||other.relative_pointer}}
    pub fn desktop_ready(self)->bool {self.keyboard && (self.absolute_pointer || self.relative_pointer)}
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
