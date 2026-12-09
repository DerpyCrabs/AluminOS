//! Pure I2C-HID 1.0 protocol & Sensel Precision Touchpad (`2C2F:0035`) decoder.
//!
//! Zero unsafe, zero MMIO. Decodes the 30-byte I2C-HID descriptor, builds
//! standard `SET_POWER`/`RESET`/`SET_REPORT` command frames, and translates
//! both Report ID 2 (relative mouse) and Report ID 3 (Windows Precision
//! Touchpad multi-touch) into native [`Event`] batches.

use crate::{Axis, Button, Event};

pub const I2C_HID_DESC_LENGTH: u16 = 30;
pub const I2C_HID_BCD_VERSION: u16 = 0x0100;

/// Sensel Haptic Touchpad on ThinkPad X1 Carbon Gen 14 (`SNSL0035:00`).
pub const SENSEL_I2C_ADDR: u8 = 0x2c;
pub const SENSEL_HID_DESC_REG: u16 = 0x0001;
pub const SENSEL_VENDOR_ID: u16 = 0x2c2f;
pub const SENSEL_PRODUCT_ID: u16 = 0x0035;

/// Parsed 30-byte Microsoft I2C-HID 1.0 descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidDescriptor {
    pub hid_desc_length: u16,
    pub bcd_version: u16,
    pub report_desc_length: u16,
    pub report_desc_register: u16,
    pub input_register: u16,
    pub max_input_length: u16,
    pub output_register: u16,
    pub max_output_length: u16,
    pub command_register: u16,
    pub data_register: u16,
    pub vendor_id: u16,
    pub product_id: u16,
    pub version_id: u16,
}

impl HidDescriptor {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 30 {
            return None;
        }
        let u16_at = |off: usize| u16::from_le_bytes([raw[off], raw[off + 1]]);
        let hid_desc_length = u16_at(0);
        let bcd_version = u16_at(2);
        if hid_desc_length != I2C_HID_DESC_LENGTH || bcd_version != I2C_HID_BCD_VERSION {
            return None;
        }
        let max_input_length = u16_at(10);
        if max_input_length < 3 || max_input_length > 1024 {
            return None;
        }
        Some(Self {
            hid_desc_length,
            bcd_version,
            report_desc_length: u16_at(4),
            report_desc_register: u16_at(6),
            input_register: u16_at(8),
            max_input_length,
            output_register: u16_at(12),
            max_output_length: u16_at(14),
            command_register: u16_at(16),
            data_register: u16_at(18),
            vendor_id: u16_at(20),
            product_id: u16_at(22),
            version_id: u16_at(24),
        })
    }

    /// 4-byte I2C write frame for `SET_POWER(ON)` (opcode 0x08, power state 0x00).
    pub fn set_power_on_cmd(self) -> [u8; 4] {
        let [lo, hi] = self.command_register.to_le_bytes();
        [lo, hi, 0x00, 0x08]
    }

    /// 4-byte I2C write frame for `RESET` (opcode 0x01).
    pub fn reset_cmd(self) -> [u8; 4] {
        let [lo, hi] = self.command_register.to_le_bytes();
        [lo, hi, 0x00, 0x01]
    }

    /// Build a `GET_REPORT` (Feature) I2C write prefix for report IDs 1..=14.
    /// Follow with a repeated-START read of `[len_lo, len_hi, report_id, data...]`.
    pub fn get_feature_cmd(self, report_id: u8) -> Option<[u8; 6]> {
        if !(1..=14).contains(&report_id) {
            return None;
        }
        let [cmd_lo, cmd_hi] = self.command_register.to_le_bytes();
        let [dat_lo, dat_hi] = self.data_register.to_le_bytes();
        // Low byte of command: report_type=Feature (0b11 << 4 = 0x30) | report_id.
        // High byte of command: opcode=GET_REPORT (0x02).
        Some([cmd_lo, cmd_hi, 0x30 | report_id, 0x02, dat_lo, dat_hi])
    }

    /// Build a `SET_REPORT` (Feature) I2C write frame for report IDs 1..=14 with
    /// a 1-byte payload (used for Precision Touchpad Input Mode 0x04 / Selective
    /// Reporting 0x06 / Haptic Intensity 0x0b).
    pub fn set_feature_u8_cmd(self, report_id: u8, value: u8) -> Option<[u8; 10]> {
        if !(1..=14).contains(&report_id) {
            return None;
        }
        let [cmd_lo, cmd_hi] = self.command_register.to_le_bytes();
        let [dat_lo, dat_hi] = self.data_register.to_le_bytes();
        // Low byte of command: report_type=Feature (0b11 << 4 = 0x30) | report_id.
        // High byte of command: opcode=SET_REPORT (0x03).
        // Data packet: [len_lo=4, len_hi=0, report_id, value].
        Some([
            cmd_lo,
            cmd_hi,
            0x30 | report_id,
            0x03,
            dat_lo,
            dat_hi,
            0x04,
            0x00,
            report_id,
            value,
        ])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contact {
    active: bool,
    id: u8,
    x: i32,
    y: i32,
}

/// Stateful decoder for I2C-HID input frames (`[len_lo, len_hi, report_id, ...]`).
pub struct TouchpadDecoder {
    prev_mouse_buttons: u8,
    prev_click: Option<Button>,
    prev_contacts: [Contact; 5],
    prev_count: u8,
    rem_x: i32,
    rem_y: i32,
    scroll_rem_x: i32,
    scroll_rem_y: i32,
}

impl Default for TouchpadDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl TouchpadDecoder {
    pub const fn new() -> Self {
        Self {
            prev_mouse_buttons: 0,
            prev_click: None,
            prev_contacts: [Contact {
                active: false,
                id: 0,
                x: 0,
                y: 0,
            }; 5],
            prev_count: 0,
            rem_x: 0,
            rem_y: 0,
            scroll_rem_x: 0,
            scroll_rem_y: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Decode one raw I2C-HID input buffer (starting with 2-byte little-endian
    /// total length) into `out`, returning the number of events emitted.
    /// Returns `0` for empty / reset-sentinel (`0x0000`) frames.
    pub fn decode_i2c_frame(&mut self, frame: &[u8], out: &mut [Event]) -> usize {
        if frame.len() < 3 {
            return 0;
        }
        let length = usize::from(u16::from_le_bytes([frame[0], frame[1]]));
        if length < 3 || length > frame.len() {
            return 0;
        }
        self.decode_report(&frame[2..length], out)
    }

    /// Decode one HID input report (starting at Report ID byte) into `out`.
    pub fn decode_report(&mut self, report: &[u8], out: &mut [Event]) -> usize {
        let Some(&report_id) = report.first() else {
            return 0;
        };
        match report_id {
            0x02 => self.decode_mouse_report(report, out),
            0x03 => self.decode_ptp_report(report, out),
            _ => 0,
        }
    }

    fn push(out: &mut [Event], count: &mut usize, event: Event) {
        if *count < out.len() {
            out[*count] = event;
            *count += 1;
        }
    }

    /// Report ID 2: `[0x02, buttons(5b), dx(i8), dy(i8)]`.
    fn decode_mouse_report(&mut self, report: &[u8], out: &mut [Event]) -> usize {
        if report.len() < 4 {
            return 0;
        }
        let buttons = report[1] & 0x1f;
        let dx = i32::from(report[2] as i8);
        let dy = i32::from(report[3] as i8);
        let mut emitted = 0;

        let changed = buttons ^ self.prev_mouse_buttons;
        self.prev_mouse_buttons = buttons;
        const MAP: [(u8, Button); 5] = [
            (1 << 0, Button::Primary),
            (1 << 1, Button::Secondary),
            (1 << 2, Button::Middle),
            (1 << 3, Button::Back),
            (1 << 4, Button::Forward),
        ];
        for (mask, button) in MAP {
            if changed & mask != 0 {
                Self::push(
                    out,
                    &mut emitted,
                    Event::Button {
                        button,
                        pressed: (buttons & mask) != 0,
                    },
                );
            }
        }
        if dx != 0 {
            Self::push(out, &mut emitted, Event::Relative { axis: Axis::X, delta: dx });
        }
        if dy != 0 {
            Self::push(out, &mut emitted, Event::Relative { axis: Axis::Y, delta: dy });
        }
        emitted
    }

    /// Report ID 3 (Windows Precision Touchpad):
    /// 1 byte ID + 5 * 5-byte contacts + 2-byte scan_time + 1-byte count + 1-byte button = 30 bytes.
    fn decode_ptp_report(&mut self, report: &[u8], out: &mut [Event]) -> usize {
        if report.len() < 30 {
            return 0;
        }
        let mut current = [Contact::default(); 5];
        let mut active_count = 0u8;
        // Microsoft Precision Touchpad spec: Contact Count (byte 28) defines
        // how many contact slots in this report are valid; trailing slots may
        // retain stale confidence/tip bytes from earlier multi-finger frames.
        let reported_slots = usize::from(report[28]).min(current.len());
        for (i, slot) in current.iter_mut().take(reported_slots).enumerate() {
            let off = 1 + i * 5;
            let flags = report[off];
            let confidence = (flags & 0x01) != 0;
            let tip = (flags & 0x02) != 0;
            let id = flags >> 2;
            let x = i32::from(u16::from_le_bytes([report[off + 1], report[off + 2]]));
            let y = i32::from(u16::from_le_bytes([report[off + 3], report[off + 4]]));
            if confidence && tip {
                *slot = Contact {
                    active: true,
                    id,
                    x,
                    y,
                };
                active_count = active_count.saturating_add(1);
            }
        }
        let click_pressed = (report[29] & 0x01) != 0;
        let mut emitted = 0;

        // Physical clickpad button: 2+ fingers -> Secondary (right click), else Primary.
        match (self.prev_click, click_pressed) {
            (None, true) => {
                let btn = if active_count >= 2 {
                    Button::Secondary
                } else {
                    Button::Primary
                };
                self.prev_click = Some(btn);
                Self::push(
                    out,
                    &mut emitted,
                    Event::Button {
                        button: btn,
                        pressed: true,
                    },
                );
            }
            (Some(btn), false) => {
                self.prev_click = None;
                Self::push(
                    out,
                    &mut emitted,
                    Event::Button {
                        button: btn,
                        pressed: false,
                    },
                );
            }
            _ => {}
        }

        if active_count == 1 && self.prev_count == 1 {
            if let Some(c) = current.iter().find(|c| c.active) {
                if let Some(p) = self.prev_contacts.iter().find(|p| p.active && p.id == c.id) {
                    // Scale 3926x2368 (~31.5 units/mm) by 1/2 with sub-pixel remainder.
                    let num_x = (c.x - p.x) + self.rem_x;
                    let num_y = (c.y - p.y) + self.rem_y;
                    let dx = num_x / 2;
                    let dy = num_y / 2;
                    self.rem_x = num_x - dx * 2;
                    self.rem_y = num_y - dy * 2;
                    if dx != 0 {
                        Self::push(out, &mut emitted, Event::Relative { axis: Axis::X, delta: dx });
                    }
                    if dy != 0 {
                        Self::push(out, &mut emitted, Event::Relative { axis: Axis::Y, delta: dy });
                    }
                }
            }
        } else if active_count == 2 && self.prev_count == 2 {
            // Average delta of matched 2-finger contacts -> smooth ScrollPrecise.
            let mut sum_dx = 0i32;
            let mut sum_dy = 0i32;
            let mut matched = 0i32;
            for c in current.iter().filter(|c| c.active) {
                if let Some(p) = self.prev_contacts.iter().find(|p| p.active && p.id == c.id) {
                    sum_dx += c.x - p.x;
                    sum_dy += c.y - p.y;
                    matched += 1;
                }
            }
            if matched > 0 {
                // Emit 120ths of a wheel step; scale 2-finger movement smoothly.
                let units_x = (sum_dx + self.scroll_rem_x) / matched;
                let units_y = (sum_dy + self.scroll_rem_y) / matched;
                self.scroll_rem_x = (sum_dx + self.scroll_rem_x) % matched;
                self.scroll_rem_y = (sum_dy + self.scroll_rem_y) % matched;
                if units_y != 0 {
                    Self::push(
                        out,
                        &mut emitted,
                        Event::ScrollPrecise {
                            axis: Axis::Y,
                            units: -units_y,
                        },
                    );
                }
                if units_x != 0 {
                    Self::push(
                        out,
                        &mut emitted,
                        Event::ScrollPrecise {
                            axis: Axis::X,
                            units: -units_x,
                        },
                    );
                }
            }
        } else {
            self.rem_x = 0;
            self.rem_y = 0;
            self.scroll_rem_x = 0;
            self.scroll_rem_y = 0;
        }

        self.prev_contacts = current;
        self.prev_count = active_count;
        emitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_i2c_hid_descriptor_and_builds_commands() {
        let mut raw = [0u8; 30];
        raw[0..2].copy_from_slice(&30u16.to_le_bytes());
        raw[2..4].copy_from_slice(&0x0100u16.to_le_bytes());
        raw[4..6].copy_from_slice(&560u16.to_le_bytes());
        raw[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
        raw[8..10].copy_from_slice(&0x0003u16.to_le_bytes());
        raw[10..12].copy_from_slice(&64u16.to_le_bytes());
        raw[16..18].copy_from_slice(&0x0005u16.to_le_bytes());
        raw[18..20].copy_from_slice(&0x0006u16.to_le_bytes());
        raw[20..22].copy_from_slice(&SENSEL_VENDOR_ID.to_le_bytes());
        raw[22..24].copy_from_slice(&SENSEL_PRODUCT_ID.to_le_bytes());

        let desc = HidDescriptor::parse(&raw).unwrap();
        assert_eq!(desc.vendor_id, SENSEL_VENDOR_ID);
        assert_eq!(desc.product_id, SENSEL_PRODUCT_ID);
        assert_eq!(desc.set_power_on_cmd(), [0x05, 0x00, 0x00, 0x08]);
        assert_eq!(desc.reset_cmd(), [0x05, 0x00, 0x00, 0x01]);
        assert_eq!(
            desc.set_feature_u8_cmd(0x04, 0x03).unwrap(),
            [0x05, 0x00, 0x34, 0x03, 0x06, 0x00, 0x04, 0x00, 0x04, 0x03]
        );
    }

    #[test]
    fn decodes_report2_mouse_and_report3_precision_touchpad() {
        let mut dec = TouchpadDecoder::new();
        let mut out = [Event::Resynchronize; 8];

        // Report ID 2: primary click + motion (+5, -3).
        let n = dec.decode_i2c_frame(&[6, 0, 0x02, 0x01, 5, (-3i8) as u8], &mut out);
        assert_eq!(
            &out[..n],
            &[
                Event::Button { button: Button::Primary, pressed: true },
                Event::Relative { axis: Axis::X, delta: 5 },
                Event::Relative { axis: Axis::Y, delta: -3 },
            ]
        );

        // Report ID 3: single-finger touch down at (1000, 500), then move to (1010, 504).
        let mut ptp = [0u8; 32];
        ptp[0..2].copy_from_slice(&32u16.to_le_bytes());
        ptp[2] = 0x03;
        ptp[3] = 0x03 | (1 << 2); // confidence + tip, id=1
        ptp[4..6].copy_from_slice(&1000u16.to_le_bytes());
        ptp[6..8].copy_from_slice(&500u16.to_le_bytes());
        ptp[30] = 1;
        assert_eq!(dec.decode_i2c_frame(&ptp, &mut out), 0);

        ptp[4..6].copy_from_slice(&1010u16.to_le_bytes());
        ptp[6..8].copy_from_slice(&504u16.to_le_bytes());
        let n = dec.decode_i2c_frame(&ptp, &mut out);
        assert_eq!(
            &out[..n],
            &[
                Event::Relative { axis: Axis::X, delta: 5 },
                Event::Relative { axis: Axis::Y, delta: 2 },
            ]
        );

        // Two-finger scroll + clickpad secondary button.
        ptp[8] = 0x03 | (2 << 2);
        ptp[9..11].copy_from_slice(&1200u16.to_le_bytes());
        ptp[11..13].copy_from_slice(&504u16.to_le_bytes());
        ptp[30] = 2;
        ptp[31] = 1; // clickpad pressed with 2 fingers -> Secondary
        let n = dec.decode_i2c_frame(&ptp, &mut out);
        assert_eq!(&out[..n], &[Event::Button { button: Button::Secondary, pressed: true }]);

        // Move both fingers down by +20 -> ScrollPrecise Y -20.
        ptp[6..8].copy_from_slice(&524u16.to_le_bytes());
        ptp[11..13].copy_from_slice(&524u16.to_le_bytes());
        ptp[31] = 0; // release clickpad
        let n = dec.decode_i2c_frame(&ptp, &mut out);
        assert_eq!(
            &out[..n],
            &[
                Event::Button { button: Button::Secondary, pressed: false },
                Event::ScrollPrecise { axis: Axis::Y, units: -20 },
            ]
        );

        // Lifting the second finger sets contact_count=1 while firmware may
        // leave stale confidence+tip bytes in slot 1: must return to 1-finger
        // pointer motion and primary click rather than staying stuck in 2-finger mode.
        ptp[30] = 1;
        // Slot 1 (ptp[8..13]) intentionally keeps its stale active contact bytes!
        ptp[4..6].copy_from_slice(&1020u16.to_le_bytes());
        ptp[6..8].copy_from_slice(&524u16.to_le_bytes());
        assert_eq!(dec.decode_i2c_frame(&ptp, &mut out), 0);

        ptp[4..6].copy_from_slice(&1030u16.to_le_bytes());
        ptp[31] = 1; // 1-finger click -> Primary
        let n = dec.decode_i2c_frame(&ptp, &mut out);
        assert_eq!(
            &out[..n],
            &[
                Event::Button { button: Button::Primary, pressed: true },
                Event::Relative { axis: Axis::X, delta: 5 },
            ]
        );
    }

    #[test]
    fn get_feature_cmd_encodes_opcode_and_registers() {
        let mut raw = [0u8; 30];
        raw[0..2].copy_from_slice(&30u16.to_le_bytes());
        raw[2..4].copy_from_slice(&0x0100u16.to_le_bytes());
        raw[10..12].copy_from_slice(&32u16.to_le_bytes());
        raw[16..18].copy_from_slice(&0x0005u16.to_le_bytes());
        raw[18..20].copy_from_slice(&0x0006u16.to_le_bytes());
        let desc = HidDescriptor::parse(&raw).unwrap();
        assert_eq!(desc.get_feature_cmd(0x04), Some([0x05, 0x00, 0x34, 0x02, 0x06, 0x00]));
        assert_eq!(desc.get_feature_cmd(0x0b), Some([0x05, 0x00, 0x3b, 0x02, 0x06, 0x00]));
        assert_eq!(desc.get_feature_cmd(0), None);
        assert_eq!(desc.get_feature_cmd(15), None);
    }
}
