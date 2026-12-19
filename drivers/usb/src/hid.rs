//! HID keyboard, pointer, touchpad and consumer controls.
use crate::{Result, usbp_ffi as ffi};
use alloc::vec::Vec;
use aluminos_input::{Axis, Button, Event, InputSink, Key, KeyState, MediaKey};

const NAMED: &[(u32, Key)] = &[
    (40, Key::Enter),
    (41, Key::Escape),
    (42, Key::Backspace),
    (43, Key::Tab),
    (57, Key::CapsLock),
    (71, Key::ScrollLock),
    (73, Key::Insert),
    (74, Key::Home),
    (75, Key::PageUp),
    (76, Key::Delete),
    (77, Key::End),
    (78, Key::PageDown),
    (79, Key::Right),
    (80, Key::Left),
    (81, Key::Down),
    (82, Key::Up),
    (83, Key::NumLock),
    (102, Key::Power),
    (0xe0, Key::LeftControl),
    (0xe1, Key::LeftShift),
    (0xe2, Key::LeftAlt),
    (0xe3, Key::LeftMeta),
    (0xe4, Key::RightControl),
    (0xe5, Key::RightShift),
    (0xe6, Key::RightAlt),
    (0xe7, Key::RightMeta),
    (0x20082, Key::Sleep),
    (0x20083, Key::Wake),
    (0x100e9, Key::Media(MediaKey::VolumeUp)),
    (0x100ea, Key::Media(MediaKey::VolumeDown)),
    (0x100e2, Key::Media(MediaKey::Mute)),
    (0x100b5, Key::Media(MediaKey::NextTrack)),
    (0x100b6, Key::Media(MediaKey::PreviousTrack)),
    (0x100b3, Key::Media(MediaKey::FastForward)),
    (0x100cd, Key::Media(MediaKey::PlayPause)),
    (0x100b7, Key::Media(MediaKey::Stop)),
    (0x1006f, Key::Media(MediaKey::BrightnessUp)),
    (0x10070, Key::Media(MediaKey::BrightnessDown)),
];

// The shared queue also carries arbitrary labels and function numbers.
// Its motion filter leaves all key payloads intact.
const LABEL: u32 = 0x0100_0000;
const FUNCTION: u32 = 0x0200_0000;

fn key_code(key: Key) -> u32 {
    match key {
        Key::Us(c) => LABEL | c as u32,
        Key::Function(n) => FUNCTION | u32::from(n),
        _ => NAMED.iter().find(|(_, k)| *k == key).unwrap().0,
    }
}

fn key(code: u32) -> Option<Key> {
    Some(match code {
        4..=29 => Key::Us((b'a' + (code as u8 - 4)) as char),
        30..=39 => Key::Us(b"1234567890"[(code - 30) as usize] as char),
        44..=56 => Key::Us(b" -=[]\\#;'\x60,./"[(code - 44) as usize] as char),
        58..=69 => Key::Function((code - 57) as u8),
        85 => Key::Us('*'),
        87 => Key::Us('+'),
        104..=115 => Key::Function((code - 91) as u8),
        FUNCTION.. => Key::Function((code - FUNCTION).try_into().ok()?),
        LABEL.. => Key::Us(char::from_u32(code - LABEL)?),
        _ => NAMED.iter().find(|(n, _)| *n == code)?.1,
    })
}

impl ffi::UsbEvent {
    pub(crate) fn encode(event: Event) -> Self {
        let (kind, code, value) = match event {
            Event::Key { key, state } => (
                1,
                key_code(key),
                match state {
                    KeyState::Pressed => 1,
                    KeyState::Released => 0,
                    KeyState::Repeat => 2,
                },
            ),
            Event::Button { button, pressed } => (2, button as u32 + 1, i32::from(pressed)),
            Event::Absolute { axis, position } => (3, axis as u32, i32::from(position)),
            Event::Relative { axis, delta } => (4, axis as u32, delta),
            Event::Scroll { axis, steps } => (5, axis as u32, steps),
            Event::ScrollPrecise { axis, units } => (6, axis as u32, units),
            Event::Pen { pressure, eraser } => (7, u32::from(eraser), i32::from(pressure)),
            Event::Resynchronize => (8, 0, 0),
        };
        Self {
            kind,
            code,
            value,
            group: 0,
        }
    }

    pub(crate) fn decode(self) -> Event {
        let Self {
            kind, code, value, ..
        } = self;
        let axis = if code == 0 { Axis::X } else { Axis::Y };
        match kind {
            1 => {
                let Some(key) = key(code) else {
                    return Event::Resynchronize;
                };
                Event::Key {
                    key,
                    state: match value {
                        0 => KeyState::Released,
                        1 => KeyState::Pressed,
                        _ => KeyState::Repeat,
                    },
                }
            }
            2 => Event::Button {
                button: match code {
                    1 => Button::Primary,
                    2 => Button::Secondary,
                    3 => Button::Middle,
                    4 => Button::Back,
                    5 => Button::Forward,
                    6 => Button::Contact,
                    _ => return Event::Resynchronize,
                },
                pressed: value != 0,
            },
            3 => Event::Absolute {
                axis,
                position: value as u16,
            },
            4 => Event::Relative { axis, delta: value },
            5 => Event::Scroll { axis, steps: value },
            6 => Event::ScrollPrecise { axis, units: value },
            7 => Event::Pen {
                pressure: value as u16,
                eraser: code != 0,
            },
            _ => Event::Resynchronize,
        }
    }
}

pub(crate) fn deliver(events: &[ffi::UsbEvent], sink: &mut dyn InputSink) {
    // At most 32 consumer bits, 20 keyboard edges or 16 mouse fields per batch.
    let mut batch = [Event::Resynchronize; 32];
    for group in events.chunk_by(|a, b| a.group == b.group) {
        for (dst, src) in batch.iter_mut().zip(group) {
            *dst = src.decode();
        }
        sink.batch(&batch[..group.len()]);
    }
}

#[derive(Default)]
pub struct Keyboard {
    held: [u8; 8],
}
impl Keyboard {
    pub fn report(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        let mut events = [ffi::UsbEvent::default(); 20];
        let r = ffi::usbp_keyboard(&mut self.held, bytes, &mut events);
        ffi::check(r.error)?;
        deliver(&events[..r.count], sink);
        Ok(())
    }
    pub fn disconnect(&mut self, sink: &mut dyn InputSink) {
        let _ = self.report(&[0; 8], sink);
    }
}

#[derive(Debug)]
pub struct Pointer {
    layout: ffi::UsbLayout,
    fields: Vec<ffi::UsbField>,
    state: ffi::UsbPointer,
    events: Vec<ffi::UsbEvent>,
}
impl Pointer {
    pub fn touchpad_resolution(&self) -> Option<[u32; 2]> {
        let [x, y] = [self.layout.rx, self.layout.ry];
        (x != 0 && y != 0).then_some([x, y])
    }
    pub fn parse(descriptor: &[u8]) -> Result<Self> {
        // Each of the 255 IDs can describe up to 512 one-bit fields.
        let mut fields = alloc::vec![ffi::UsbField::default();16];
        let layout = loop {
            let layout = ffi::usbp_layout(descriptor, &mut fields);
            if layout.error != 1 || fields.len() >= 256 * 512 {
                ffi::check(layout.error)?;
                break layout;
            }
            fields.resize(fields.len() * 2, ffi::UsbField::default());
        };
        fields.truncate(layout.fields);
        let events = alloc::vec![ffi::UsbEvent::default();(layout.fields+6).max(16)];
        Ok(Self {
            layout,
            fields,
            state: Default::default(),
            events,
        })
    }
    pub fn absolute(&self) -> bool {
        self.layout.absolute
    }
    fn update(&mut self, bytes: &[u8], off: bool, sink: &mut dyn InputSink) -> Result<()> {
        self.state = ffi::usbp_pointer(
            self.state,
            self.layout,
            &mut self.fields,
            bytes,
            off,
            &mut self.events,
        );
        // An auxiliary key can change before a later selector fails validation.
        deliver(&self.events[..self.state.count], sink);
        ffi::check(self.state.error)
    }
    pub fn report(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        self.update(bytes, false, sink)
    }
    pub fn disconnect(&mut self, sink: &mut dyn InputSink) {
        let _ = self.update(&[], true, sink);
    }
}

pub struct ConsumerButtons {
    usages: [u16; 32],
    state: ffi::UsbButtons,
}
impl ConsumerButtons {
    pub fn parse(descriptor: &[u8]) -> Result<Self> {
        let mut usages = [0; 32];
        let state = ffi::usbp_buttons(descriptor, &mut usages);
        ffi::check(state.error)?;
        Ok(Self { usages, state })
    }
    pub fn report(&mut self, bytes: &[u8], mut change: impl FnMut(u16, bool)) -> Result<()> {
        let mut events = [ffi::UsbEvent::default(); 32];
        self.state =
            ffi::usbp_consumer_keys(self.state, &self.usages, bytes, true, false, &mut events);
        ffi::check(self.state.error)?;
        for e in &events[..self.state.count] {
            change(e.code as u16, e.value != 0);
        }
        Ok(())
    }
    fn update(&mut self, bytes: &[u8], off: bool, sink: &mut dyn InputSink) -> Result<()> {
        let mut events = [ffi::UsbEvent::default(); 32];
        self.state =
            ffi::usbp_consumer_keys(self.state, &self.usages, bytes, false, off, &mut events);
        ffi::check(self.state.error)?;
        deliver(&events[..self.state.count], sink);
        Ok(())
    }
    pub fn input(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        self.update(bytes, false, sink)
    }
    pub fn disconnect(&mut self, sink: &mut dyn InputSink) {
        let _ = self.update(&[], true, sink);
    }
}

#[cfg(test)]
mod keyboard_mapping_tests {
    use super::*;

    #[test]
    fn keypad_enter_holds_enter_until_both_keys_are_released() {
        #[derive(Default)]
        struct Sink(alloc::vec::Vec<Event>);
        impl InputSink for Sink {
            fn batch(&mut self, events: &[Event]) {
                self.0.extend_from_slice(events);
            }
        }
        let mut keyboard = Keyboard::default();
        let mut sink = Sink::default();
        for [first, second] in [[40, 0], [40, 88], [88, 0], [0, 0]] {
            keyboard
                .report(&[0, 0, first, second, 0, 0, 0, 0], &mut sink)
                .unwrap();
        }
        assert_eq!(
            sink.0.as_slice(),
            &[
                Event::Key {
                    key: Key::Enter,
                    state: KeyState::Pressed
                },
                Event::Key {
                    key: Key::Enter,
                    state: KeyState::Released
                },
            ]
        );
    }
}
