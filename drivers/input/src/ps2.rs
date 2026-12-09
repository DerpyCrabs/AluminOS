//! Pure PS/2 (`i8042`) Set-1 keyboard scancode decoder and ACPI FADT 8042 probe.
use crate::{Event, Key, KeyState, MediaKey};

/// Returns true when the ACPI FADT explicitly advertises an `8042` keyboard
/// controller (`IAPC_BOOT_ARCH` bit 1 at offset 109..111, FADT revision >= 2).
pub fn fadt_has_8042(fadt: &[u8]) -> bool {
    if fadt.len() < 111 || fadt.get(8).copied().unwrap_or(0) < 2 {
        return false;
    }
    let boot_arch = u16::from_le_bytes([fadt[109], fadt[110]]);
    (boot_arch & (1 << 1)) != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prefix {
    None,
    E0,
    E1(u8),
}

/// Stateful AT/PS/2 Set-1 scancode decoder.
///
/// Tracks pressed physical scancodes to distinguish `Pressed` from `Repeat` and
/// suppresses unmatched break codes.
pub struct Set1Decoder {
    prefix: Prefix,
    held: [u64; 4],
}

impl Default for Set1Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Set1Decoder {
    pub const fn new() -> Self {
        Self {
            prefix: Prefix::None,
            held: [0; 4],
        }
    }

    pub fn reset(&mut self) {
        self.prefix = Prefix::None;
        self.held = [0; 4];
    }

    /// Feed one raw byte read from i8042 data port `0x60` (keyboard channel only).
    pub fn feed(&mut self, byte: u8) -> Option<Event> {
        // Ignore controller/keyboard protocol responses.
        if matches!(byte, 0x00 | 0xAA | 0xEE | 0xFA | 0xFE | 0xFF) {
            return None;
        }
        match self.prefix {
            Prefix::E1(remaining) => {
                self.prefix = if remaining <= 1 {
                    Prefix::None
                } else {
                    Prefix::E1(remaining - 1)
                };
                return None;
            }
            Prefix::None => {
                if byte == 0xE0 {
                    self.prefix = Prefix::E0;
                    return None;
                }
                if byte == 0xE1 {
                    // Pause/Break emits E1 1D 45 E1 9D C5 (5 remaining bytes).
                    self.prefix = Prefix::E1(5);
                    return None;
                }
            }
            Prefix::E0 => {}
        }

        let extended = matches!(self.prefix, Prefix::E0);
        self.prefix = Prefix::None;

        // Ignore synthetic shift wrap emitted by some controllers around E0 arrows/PrintScreen.
        if extended && matches!(byte, 0x2A | 0xAA | 0x36 | 0xB6) {
            return None;
        }

        let released = (byte & 0x80) != 0;
        let code = byte & 0x7f;
        let key = if extended {
            decode_e0(code)?
        } else {
            decode_base(code)?
        };

        let slot = usize::from(code) + if extended { 128 } else { 0 };
        let word = slot / 64;
        let bit = 1u64 << (slot % 64);
        let was_held = (self.held[word] & bit) != 0;

        let state = if released {
            if !was_held {
                return None;
            }
            self.held[word] &= !bit;
            KeyState::Released
        } else if was_held {
            KeyState::Repeat
        } else {
            self.held[word] |= bit;
            KeyState::Pressed
        };

        Some(Event::Key { key, state })
    }
}

fn decode_base(code: u8) -> Option<Key> {
    Some(match code {
        0x01 => Key::Escape,
        0x02 => Key::Us('1'),
        0x03 => Key::Us('2'),
        0x04 => Key::Us('3'),
        0x05 => Key::Us('4'),
        0x06 => Key::Us('5'),
        0x07 => Key::Us('6'),
        0x08 => Key::Us('7'),
        0x09 => Key::Us('8'),
        0x0A => Key::Us('9'),
        0x0B => Key::Us('0'),
        0x0C => Key::Us('-'),
        0x0D => Key::Us('='),
        0x0E => Key::Backspace,
        0x0F => Key::Tab,
        0x10 => Key::Us('q'),
        0x11 => Key::Us('w'),
        0x12 => Key::Us('e'),
        0x13 => Key::Us('r'),
        0x14 => Key::Us('t'),
        0x15 => Key::Us('y'),
        0x16 => Key::Us('u'),
        0x17 => Key::Us('i'),
        0x18 => Key::Us('o'),
        0x19 => Key::Us('p'),
        0x1A => Key::Us('['),
        0x1B => Key::Us(']'),
        0x1C => Key::Enter,
        0x1D => Key::LeftControl,
        0x1E => Key::Us('a'),
        0x1F => Key::Us('s'),
        0x20 => Key::Us('d'),
        0x21 => Key::Us('f'),
        0x22 => Key::Us('g'),
        0x23 => Key::Us('h'),
        0x24 => Key::Us('j'),
        0x25 => Key::Us('k'),
        0x26 => Key::Us('l'),
        0x27 => Key::Us(';'),
        0x28 => Key::Us('\''),
        0x29 => Key::Us('`'),
        0x2A => Key::LeftShift,
        0x2B => Key::Us('\\'),
        0x2C => Key::Us('z'),
        0x2D => Key::Us('x'),
        0x2E => Key::Us('c'),
        0x2F => Key::Us('v'),
        0x30 => Key::Us('b'),
        0x31 => Key::Us('n'),
        0x32 => Key::Us('m'),
        0x33 => Key::Us(','),
        0x34 => Key::Us('.'),
        0x35 => Key::Us('/'),
        0x36 => Key::RightShift,
        0x37 => Key::Us('*'),
        0x38 => Key::LeftAlt,
        0x39 => Key::Us(' '),
        0x3A => Key::CapsLock,
        0x3B => Key::Function(1),
        0x3C => Key::Function(2),
        0x3D => Key::Function(3),
        0x3E => Key::Function(4),
        0x3F => Key::Function(5),
        0x40 => Key::Function(6),
        0x41 => Key::Function(7),
        0x42 => Key::Function(8),
        0x43 => Key::Function(9),
        0x44 => Key::Function(10),
        0x45 => Key::NumLock,
        0x46 => Key::ScrollLock,
        0x47 => Key::Home,
        0x48 => Key::Up,
        0x49 => Key::PageUp,
        0x4A => Key::Us('-'),
        0x4B => Key::Left,
        0x4D => Key::Right,
        0x4E => Key::Us('+'),
        0x4F => Key::End,
        0x50 => Key::Down,
        0x51 => Key::PageDown,
        0x52 => Key::Insert,
        0x53 => Key::Delete,
        0x57 => Key::Function(11),
        0x58 => Key::Function(12),
        _ => return None,
    })
}

fn decode_e0(code: u8) -> Option<Key> {
    Some(match code {
        0x10 => Key::Media(MediaKey::PreviousTrack),
        0x19 => Key::Media(MediaKey::NextTrack),
        0x1C => Key::Enter,
        0x1D => Key::RightControl,
        0x20 => Key::Media(MediaKey::Mute),
        0x22 => Key::Media(MediaKey::PlayPause),
        0x24 => Key::Media(MediaKey::Stop),
        0x2E => Key::Media(MediaKey::VolumeDown),
        0x30 => Key::Media(MediaKey::VolumeUp),
        0x35 => Key::Us('/'),
        0x38 => Key::RightAlt,
        0x47 => Key::Home,
        0x48 => Key::Up,
        0x49 => Key::PageUp,
        0x4B => Key::Left,
        0x4C => Key::Media(MediaKey::BrightnessDown),
        0x4D => Key::Right,
        0x4F => Key::End,
        0x50 => Key::Down,
        0x51 => Key::PageDown,
        0x52 => Key::Insert,
        0x53 => Key::Delete,
        0x54 => Key::Media(MediaKey::BrightnessUp),
        0x5B => Key::LeftMeta,
        0x5C => Key::RightMeta,
        0x5E => Key::Power,
        0x5F => Key::Sleep,
        0x63 => Key::Wake,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
