// SPDX-License-Identifier: GPL-2.0
//! Progressive RGB primary IMP encoder (1..=4 heads/windows, pitch or block-linear).
//! R615.78.08 ctrlc372chnc.h defines NVC372_CTRL_IS_MODE_POSSIBLE_PARAMS.
//! Its arrays are packed by count. The entries carry the physical indices.
#![forbid(unsafe_code)]

use super::edid::Timing;

/// NVC372_DISPLAY_SW, allocated under NV01_DEVICE_0 with no parameters.
pub(crate) const CLASS: u32 = 0xc372;
/// NVC372_CTRL_CMD_IS_MODE_POSSIBLE on that software object.
pub(crate) const COMMAND: u32 = 0xc3720101;
/// CONTROL parameter bytes, excluding its RPC header.
pub(crate) const SIZE: usize = 2048;
/// Maximum simultaneous heads validated in a single IMP request.
pub(crate) const MAX_HEADS: usize = 4;

const HEAD_STRIDE: usize = 92;
const WINDOW: usize = 744; // header + 8 heads of 92 bytes
const WINDOW_STRIDE: usize = 36;
const OPTIONS: usize = WINDOW + 32 * WINDOW_STRIDE;
const POSSIBLE: usize = OPTIONS + 8;
const USE_CACHED_PERF: usize = 2044;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Length,
    Mismatch,
    Rejected,
}

/// Minimum performance levels reported by IMP. An accepted query does not
/// reserve bandwidth or program clocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Performance {
    pub(crate) virtual_state: u32,
    pub(crate) pstate: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct Mode {
    timing: Timing,
    head: u32,
    window: u32,
    /// Layout enum: 0 = PITCH_BLOCKLINEAR, 1 = PITCH, 2 = BLOCKLINEAR.
    layout: u8,
    /// Cursor size in 32-pixel units (0 = disabled, 1 = 32px, 2 = 64px, 4 = 128px, 8 = 256px).
    cursor_size_32p: u8,
}

impl Mode {
    /// Require integral kHz and timing intervals representable by C67D.
    pub(crate) fn new(timing: Timing, head: u32, window: u32) -> Option<Self> {
        Self::with_options(timing, head, window, 1, 0)
    }

    /// Construct a head/window mode with explicit layout mask and cursor size (in 32px units).
    pub(crate) fn with_options(
        timing: Timing,
        head: u32,
        window: u32,
        layout: u8,
        cursor_size_32p: u8,
    ) -> Option<Self> {
        let t = timing;
        let axis = |active, start, end, total| {
            (1..=8192).contains(&active)
                && active < start
                && start < end
                && end < total
                && total < 1u32 << 15
        };
        if head >= 8
            || window >= 32
            || layout > 2
            || !matches!(cursor_size_32p, 0 | 1 | 2 | 4 | 8)
            || t.pixel_hz == 0
            || t.pixel_hz >= 1 << 31
            || t.pixel_hz % 1000 != 0
            || !axis(t.width, t.hsync_start, t.hsync_end, t.htotal)
            || !axis(t.height, t.vsync_start, t.vsync_end, t.vtotal)
        {
            return None;
        }
        Some(Self {
            timing,
            head,
            window,
            layout,
            cursor_size_32p,
        })
    }

    pub(crate) fn encode(&self, params: &mut [u8]) -> Result<(), Error> {
        Plan::new(&[*self]).ok_or(Error::Mismatch)?.encode(params)
    }

    pub(crate) fn check(&self, params: &[u8]) -> Result<Performance, Error> {
        Plan::new(&[*self]).ok_or(Error::Mismatch)?.check(params)
    }
}

/// Multi-head IMP query covering 1..=4 simultaneous active heads and windows.
#[derive(Clone, Copy)]
pub(crate) struct Plan {
    count: usize,
    modes: [Option<Mode>; MAX_HEADS],
}

impl Plan {
    /// Validate non-empty, disjoint head and window indices.
    pub(crate) fn new(inputs: &[Mode]) -> Option<Self> {
        if inputs.is_empty() || inputs.len() > MAX_HEADS {
            return None;
        }
        let mut heads_mask = 0u32;
        let mut wins_mask = 0u32;
        let mut modes = [None; MAX_HEADS];
        for (i, &m) in inputs.iter().enumerate() {
            if heads_mask & (1 << m.head) != 0 || wins_mask & (1 << m.window) != 0 {
                return None;
            }
            heads_mask |= 1 << m.head;
            wins_mask |= 1 << m.window;
            modes[i] = Some(m);
        }
        Some(Self {
            count: inputs.len(),
            modes,
        })
    }

    // Visit the non-reserved input words in strictly increasing offset order
    // for both encoding and reply echo verification.
    fn fields(&self, mut word: impl FnMut(usize, u32)) {
        let n = self.count as u32;
        word(4, n | (n << 8)); // numHeads and numWindows
        for i in 0..self.count {
            let m = self.modes[i].unwrap();
            let t = m.timing;
            let x = t.htotal - t.hsync_start;
            let y = t.vtotal - t.vsync_start;
            let base = 8 + i * HEAD_STRIDE;
            word(base, m.head);
            word(base + 4, t.pixel_hz / 1000);
            word(base + 8, t.htotal);
            word(base + 12, t.vtotal);
            word(base + 16, t.width + x - 1);
            word(base + 20, t.height + y - 1);
            word(base + 24, x - 1);
            word(base + 28, y - 1);
            word(base + 44, 16); // NV_DISP_LOCK_PIN_UNSPECIFIED, no lock
            word(base + 52, 16);
            word(base + 56, 1024); // unit scaling in 1/1024 increments
            word(base + 60, 1024);
            word(base + 64, 2); // output scaler vertical taps
            word(base + 68, y | ((t.vsync_start - t.height) << 16)); // minimum frame idle
            if m.cursor_size_32p != 0 {
                word(base + 72, u32::from(m.cursor_size_32p) << 8); // lut = 0, cursorSize32p
            }
        }
        for i in 0..self.count {
            let m = self.modes[i].unwrap();
            let wbase = WINDOW + i * WINDOW_STRIDE;
            word(wbase, m.window);
            word(wbase + 4, m.head);
            word(wbase + 8, 4); // NVC372_CTRL_FORMAT_RGB_PACKED_4_BPP
            word(wbase + 16, m.timing.width);
            word(wbase + 20, 1024);
            word(wbase + 24, 1024);
            word(wbase + 28, 2); // input scaler vertical taps
            if m.layout != 0 {
                word(wbase + 32, u32::from(m.layout) << 8); // tmoLut = 0, surfaceLayout
            }
        }
        word(OPTIONS, 2); // NEED_MIN_VPSTATE
    }

    pub(crate) fn encode(&self, params: &mut [u8]) -> Result<(), Error> {
        if params.len() != SIZE {
            return Err(Error::Length);
        }
        params.fill(0);
        self.fields(|at, value| params[at..at + 4].copy_from_slice(&value.to_le_bytes()));
        Ok(())
    }

    /// Check the echoed inputs after the caller has matched the CONTROL reply
    /// and validated RM status. bUseCachedPerfState is an input after the outputs.
    pub(crate) fn check(&self, params: &[u8]) -> Result<Performance, Error> {
        if params.len() != SIZE {
            return Err(Error::Length);
        }
        let mut next = 0;
        let mut matches = true;
        self.fields(|at, value| {
            matches &= params[next..at].iter().all(|&b| b == 0)
                && params[at..at + 4] == value.to_le_bytes();
            next = at + 4;
        });
        if !matches
            || params[next..POSSIBLE].iter().any(|&b| b != 0)
            || params[USE_CACHED_PERF] != 0
        {
            return Err(Error::Mismatch);
        }
        if params[POSSIBLE] != 1 {
            return Err(Error::Rejected);
        }
        let read = |at: usize| {
            u32::from_le_bytes([params[at], params[at + 1], params[at + 2], params[at + 3]])
        };
        Ok(Performance {
            virtual_state: read(1916),
            pstate: read(1920),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RF10T: Timing = Timing {
        width: 1920,
        height: 1280,
        pixel_hz: 164_820_000,
        hsync_start: 1968,
        hsync_end: 2000,
        htotal: 2050,
        vsync_start: 1283,
        vsync_end: 1289,
        vtotal: 1340,
        hsync_positive: true,
        vsync_positive: false,
    };

    #[test]
    fn one_packed_head_and_window() {
        let mode = Mode::new(RF10T, 7, 31).unwrap();
        let mut data = [0xff; SIZE];
        mode.encode(&mut data).unwrap();
        let mut expected = [0; 2048];
        expected[4..6].copy_from_slice(&[1, 1]);
        expected[8] = 7;
        for (i, value) in [164_820u32, 2050, 1340, 2001, 1336, 81, 56]
            .into_iter()
            .enumerate()
        {
            expected[12 + i * 4..16 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        expected[52] = 16;
        expected[60] = 16;
        expected[65] = 4;
        expected[69] = 4;
        expected[72] = 2;
        expected[76] = 57;
        expected[78] = 3;
        expected[744] = 31;
        expected[748] = 7;
        expected[752] = 4;
        expected[760..764].copy_from_slice(&1920u32.to_le_bytes());
        expected[765] = 4;
        expected[769] = 4;
        expected[772] = 2;
        expected[777] = 1;
        expected[1896] = 2;
        assert_eq!(data, expected);
    }

    #[test]
    fn verify_echo_and_positive_result_before_using_clocks() {
        let mode = Mode::new(RF10T, 0, 0).unwrap();
        let mut data = [0; SIZE];
        mode.encode(&mut data).unwrap();
        data[1916..1920].copy_from_slice(&0x1234u32.to_le_bytes());
        data[1920..1924].copy_from_slice(&8u32.to_le_bytes());
        for status in [0, 2, 255] {
            data[1904] = status;
            assert_eq!(mode.check(&data), Err(Error::Rejected));
        }
        data[1904] = 1;
        assert_eq!(
            mode.check(&data),
            Ok(Performance {
                virtual_state: 0x1234,
                pstate: 8
            })
        );
        for i in (0..1904).chain([2044]) {
            data[i] ^= 1;
            assert_eq!(mode.check(&data), Err(Error::Mismatch), "input byte {i}");
            data[i] ^= 1;
        }
    }

    #[test]
    fn reject_invalid_inputs() {
        for t in [
            Timing {
                pixel_hz: 164_820_001,
                ..RF10T
            },
            Timing {
                pixel_hz: 0,
                ..RF10T
            },
            Timing {
                hsync_start: 1920,
                ..RF10T
            },
            Timing {
                vsync_end: 1340,
                ..RF10T
            },
            Timing {
                htotal: 32768,
                ..RF10T
            },
        ] {
            assert!(Mode::new(t, 0, 0).is_none());
        }
        assert!(Mode::new(RF10T, 8, 0).is_none());
        assert!(Mode::new(RF10T, 0, 32).is_none());
        let mode = Mode::new(RF10T, 0, 0).unwrap();
        let mut data = [0xaa; SIZE + 1];
        for n in [0, SIZE - 1, SIZE + 1] {
            assert_eq!(mode.encode(&mut data[..n]), Err(Error::Length));
            assert_eq!(mode.check(&data[..n]), Err(Error::Length));
            assert_eq!(data, [0xaa; SIZE + 1]);
        }
    }

    #[test]
    fn multi_head_plan_packs_disjoint_heads_and_windows() {
        let m0 = Mode::with_options(RF10T, 0, 0, 1, 2).unwrap();
        let m1 = Mode::with_options(
            Timing {
                width: 1920,
                height: 1080,
                pixel_hz: 148_500_000,
                hsync_start: 2008,
                hsync_end: 2052,
                htotal: 2200,
                vsync_start: 1084,
                vsync_end: 1089,
                vtotal: 1125,
                hsync_positive: true,
                vsync_positive: true,
            },
            1,
            1,
            2,
            2,
        )
        .unwrap();
        // Conflicting head or window rejected.
        assert!(Plan::new(&[m0, Mode::new(RF10T, 0, 2).unwrap()]).is_none());
        assert!(Plan::new(&[m0, Mode::new(RF10T, 2, 0).unwrap()]).is_none());
        let plan = Plan::new(&[m0, m1]).unwrap();
        let mut buf = [0u8; SIZE];
        plan.encode(&mut buf).unwrap();
        assert_eq!(buf[4], 2);
        assert_eq!(buf[5], 2);
        assert_eq!(buf[8], 0);
        assert_eq!(buf[8 + 73], 2); // head 0 cursorSize32p
        assert_eq!(buf[8 + HEAD_STRIDE], 1);
        assert_eq!(buf[8 + HEAD_STRIDE + 73], 2); // head 1 cursorSize32p
        assert_eq!(buf[WINDOW], 0);
        assert_eq!(buf[WINDOW + 33], 1); // pitch
        assert_eq!(buf[WINDOW + WINDOW_STRIDE], 1);
        assert_eq!(buf[WINDOW + WINDOW_STRIDE + 4], 1);
        assert_eq!(buf[WINDOW + WINDOW_STRIDE + 33], 2); // block-linear
        buf[POSSIBLE] = 1;
        buf[1916..1920].copy_from_slice(&5u32.to_le_bytes());
        buf[1920..1924].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(
            plan.check(&buf),
            Ok(Performance {
                virtual_state: 5,
                pstate: 8
            })
        );
    }
}
