//! PS/2 keyboard and mouse decoding and ACPI FADT 8042 probe.
use crate::{Event, ic_ffi, pointer_batch};

/// Returns true when the ACPI FADT explicitly advertises an `8042` keyboard
/// controller (`IAPC_BOOT_ARCH` bit 1 at offset 109..111, FADT revision >= 2).
pub fn fadt_has_8042(fadt: &[u8]) -> bool {
    ic_ffi::ic_8042(fadt)
}

/// Stateful AT/PS/2 Set-1 scancode decoder.
///
/// Tracks pressed physical scancodes to distinguish `Pressed` from `Repeat` and
/// suppresses unmatched break codes.
pub struct Set1Decoder {
    state: ic_ffi::IcKeyboard,
}

impl Default for Set1Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Set1Decoder {
    pub const fn new() -> Self {
        Self {
            state: ic_ffi::IcKeyboard {
                held: [0; 4],
                extended: false,
                release: false,
                skip: 0,
            },
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Feed one byte from the keyboard channel.
    pub fn feed(&mut self, byte: u8) -> Option<Event> {
        Event::from_codec(ic_ffi::ic_key(&mut self.state, 1, byte))
    }
}

/// PS/2 mouse with device ID 0 (standard), 3 (wheel) or 4 (five buttons).
pub struct MouseDecoder {
    id: u8,
    state: ic_ffi::IcMouse,
}

impl MouseDecoder {
    pub fn new(id: u8) -> Self {
        Self { id, state: ic_ffi::IcMouse::default() }
    }

    pub fn reset(&mut self) {
        self.state = ic_ffi::IcMouse::default();
    }

    /// Feed one byte from the auxiliary channel. A complete packet yields up to eight events.
    pub fn feed(&mut self, byte: u8, out: &mut [Event]) -> usize {
        pointer_batch(out, |events| ic_ffi::ic_mouse(&mut self.state, self.id, byte, events))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, Button, Key, KeyState, MediaKey};

    #[test]
    fn mouse_emits_complete_packet_in_button_motion_wheel_order() {
        let mut dec = MouseDecoder::new(4);
        let mut out = [Event::Resynchronize; 8];
        for byte in [0, 0x1f, 2, 200] {
            assert_eq!(dec.feed(byte, &mut out), 0);
        }
        assert_eq!(dec.feed(0x3f, &mut out), 8);
        assert_eq!(out, [
            Event::Button { button: Button::Primary, pressed: true },
            Event::Button { button: Button::Secondary, pressed: true },
            Event::Button { button: Button::Middle, pressed: true },
            Event::Button { button: Button::Back, pressed: true },
            Event::Button { button: Button::Forward, pressed: true },
            Event::Relative { axis: Axis::X, delta: -254 },
            Event::Relative { axis: Axis::Y, delta: -200 },
            Event::Scroll { axis: Axis::Y, steps: -1 },
        ]);
        dec.reset();
        for byte in [8, 0, 0, 0] {
            assert_eq!(dec.feed(byte, &mut out), 0);
        }
    }

    #[test]
    fn reset_clears_held_keys_and_prefix() {
        let mut dec = Set1Decoder::new();
        let press = Some(Event::Key { key: Key::Function(12), state: KeyState::Pressed });
        assert_eq!(dec.feed(0x58), press);
        assert_eq!(dec.feed(0xe0), None);
        dec.reset();
        assert_eq!(dec.feed(0x58), press);
    }

    #[test]
    fn decodes_press_repeat_release_and_extended_keys() {
        let mut dec = Set1Decoder::new();
        // Press, repeat, release 'a' (0x1E / 0x9E)
        assert_eq!(dec.feed(0x1E), Some(Event::Key { key: Key::Us('a'), state: KeyState::Pressed }));
        assert_eq!(dec.feed(0x1E), Some(Event::Key { key: Key::Us('a'), state: KeyState::Repeat }));
        assert_eq!(dec.feed(0x9E), Some(Event::Key { key: Key::Us('a'), state: KeyState::Released }));
        // Duplicate release is suppressed.
        assert_eq!(dec.feed(0x9E), None);

        // Extended E0 Up arrow + LeftMeta + VolumeUp
        assert_eq!(dec.feed(0xE0), None);
        assert_eq!(dec.feed(0x48), Some(Event::Key { key: Key::Up, state: KeyState::Pressed }));
        assert_eq!(dec.feed(0xE0), None);
        assert_eq!(dec.feed(0xC8), Some(Event::Key { key: Key::Up, state: KeyState::Released }));

        assert_eq!(dec.feed(0xE0), None);
        assert_eq!(dec.feed(0x5B), Some(Event::Key { key: Key::LeftMeta, state: KeyState::Pressed }));
        assert_eq!(dec.feed(0xE0), None);
        assert_eq!(dec.feed(0x30), Some(Event::Key { key: Key::Media(MediaKey::VolumeUp), state: KeyState::Pressed }));
    }

    #[test]
    fn ignores_protocol_responses_and_pause_sequence_without_desync() {
        let mut dec = Set1Decoder::new();
        for b in [0x00, 0xAA, 0xFA, 0xFE, 0xFF] {
            assert_eq!(dec.feed(b), None);
        }
        // Pause/Break E1 1D 45 E1 9D C5
        for b in [0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5] {
            assert_eq!(dec.feed(b), None);
        }
        // Next normal key still decodes cleanly.
        assert_eq!(dec.feed(0x1C), Some(Event::Key { key: Key::Enter, state: KeyState::Pressed }));
    }

    #[test]
    fn fadt_8042_flag_requires_rev2_and_bit1() {
        let mut fadt = [0u8; 116];
        assert!(!fadt_has_8042(&fadt[..100]));
        fadt[8] = 1;
        fadt[109..111].copy_from_slice(&0x0002u16.to_le_bytes());
        assert!(!fadt_has_8042(&fadt));
        fadt[8] = 6;
        assert!(fadt_has_8042(&fadt));
        fadt[109..111].copy_from_slice(&0x0001u16.to_le_bytes());
        assert!(!fadt_has_8042(&fadt));
    }
}
