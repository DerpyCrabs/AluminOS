//! Pure I2C-HID 1.0 protocol & Sensel Precision Touchpad (`2C2F:0035`) decoder.
//!
//! Decodes the 30-byte I2C-HID descriptor, builds
//! standard `SET_POWER`/`RESET`/`SET_REPORT` command frames, and translates
//! both Report ID 2 (relative mouse) and Report ID 3 (Windows Precision
//! Touchpad multi-touch) into native [`Event`] batches.

use crate::{Event, ic_ffi, pointer_batch};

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
        let d = ic_ffi::ic_descriptor(raw);
        if d.length == 0 {
            return None;
        }
        Some(Self {
            hid_desc_length: d.length,
            bcd_version: d.bcd,
            report_desc_length: d.layout_length,
            report_desc_register: d.layout_reg,
            input_register: d.input_reg,
            max_input_length: d.max_input,
            output_register: d.output_reg,
            max_output_length: d.max_output,
            command_register: d.command_reg,
            data_register: d.data_reg,
            vendor_id: d.vendor,
            product_id: d.product,
            version_id: d.version,
        })
    }

    fn command<const N: usize>(self, op: u8, id: u8, value: u8) -> Option<[u8; N]> {
        let registers = ic_ffi::IcDescriptor {
            command_reg: self.command_register,
            data_reg: self.data_register,
            ..Default::default()
        };
        let mut frame = [0; N];
        (ic_ffi::ic_command(registers, op, id, value, &mut frame) == N).then_some(frame)
    }

    /// 4-byte I2C write frame for `SET_POWER(ON)` (opcode 0x08, power state 0x00).
    pub fn set_power_on_cmd(self) -> [u8; 4] {
        self.command(8, 0, 0).expect("fixed SET_POWER frame")
    }

    /// 4-byte I2C write frame for `RESET` (opcode 0x01).
    pub fn reset_cmd(self) -> [u8; 4] {
        self.command(1, 0, 0).expect("fixed RESET frame")
    }

    /// Build a `GET_REPORT` (Feature) I2C write prefix for report IDs 1..=14.
    /// Follow with a repeated-START read of `[len_lo, len_hi, report_id, data...]`.
    pub fn get_feature_cmd(self, report_id: u8) -> Option<[u8; 6]> {
        self.command(2, report_id, 0)
    }

    /// Build a `SET_REPORT` (Feature) I2C write frame for report IDs 1..=14 with
    /// a 1-byte payload (used for Precision Touchpad Input Mode 0x04 / Selective
    /// Reporting 0x06 / Haptic Intensity 0x0b).
    pub fn set_feature_u8_cmd(self, report_id: u8, value: u8) -> Option<[u8; 10]> {
        self.command(3, report_id, value)
    }
}

/// Stateful decoder for I2C-HID input frames (`[len_lo, len_hi, report_id, ...]`).
pub struct TouchpadDecoder {
    state: ic_ffi::IcTouch,
}

impl Default for TouchpadDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl TouchpadDecoder {
    pub const fn new() -> Self {
        Self {
            state: ic_ffi::IcTouch {
                points: [ic_ffi::IcPoint { active: false, id: 0, x: 0, y: 0 }; 5],
                count: 0,
                held: 0,
                click: 0,
                rx: 0,
                ry: 0,
                sx: 0,
                sy: 0,
            },
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Decode one raw I2C-HID input buffer (starting with 2-byte little-endian
    /// total length) into `out`, returning the number of events emitted.
    /// Returns `0` for empty / reset-sentinel (`0x0000`) frames.
    pub fn decode_i2c_frame(&mut self, frame: &[u8], out: &mut [Event]) -> usize {
        pointer_batch(out, |events| ic_ffi::ic_touch(&mut self.state, frame, true, events))
    }

    /// Decode one HID input report (starting at Report ID byte) into `out`.
    pub fn decode_report(&mut self, report: &[u8], out: &mut [Event]) -> usize {
        pointer_batch(out, |events| ic_ffi::ic_touch(&mut self.state, report, false, events))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, Button};

    #[test]
    fn short_buffers_advance_buttons_and_bad_frames_leave_them_held() {
        let mut dec = TouchpadDecoder::new();
        let mut out = [Event::Resynchronize; 3];
        assert_eq!(dec.decode_report(&[2, 3, 5, 6], &mut out[..1]), 1);
        assert_eq!(out[0], Event::Button { button: Button::Primary, pressed: true });
        assert_eq!(dec.decode_i2c_frame(&[7, 0, 2, 0, 0, 0], &mut out), 0);
        assert_eq!(dec.decode_report(&[2, 3, 0, 0], &mut out), 0);
        assert_eq!(dec.decode_report(&[2, 0, 0, 0], &mut []), 0);
        assert_eq!(dec.decode_report(&[2, 0, 0, 0], &mut out), 0);
        assert_eq!(out[1..], [Event::Resynchronize; 2]);
    }

    #[test]
    fn descriptor_requires_valid_length_version_and_input_size() {
        let mut raw = [0; 30];
        raw[..4].copy_from_slice(&[30, 0, 0, 1]);
        for size in [2u16, 3, 1024, 1025] {
            raw[10..12].copy_from_slice(&size.to_le_bytes());
            assert_eq!(HidDescriptor::parse(&raw).is_some(), matches!(size, 3 | 1024));
        }
        raw[10..12].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(HidDescriptor::parse(&raw[..29]), None);
        raw[3] = 2;
        assert_eq!(HidDescriptor::parse(&raw), None);
    }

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
