// SPDX-License-Identifier: GPL-2.0
//! GA106 C67D core channel for progressive 8-bit RGB, one window per head.
//! Packet layout and UPDATE ordering follow AluminOS nvidia_gpu_ctrl/methods.derp
//! and nvidia_probe.rs. The caller owns resource allocation, IMP and link training.
#![forbid(unsafe_code)]

/// Invalid KMS state or C67D submission parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// An axis has an empty interval or exceeds a hardware field.
    Timing,
    /// Pixel rate is zero or beyond the output's limit.
    Clock,
    /// Unsupported route or invalid resource index.
    Route,
    /// Empty commit or two routes share a resource.
    Conflict,
    /// Null context or invalid completion slot in the 4 KiB notifier.
    Notifier,
    /// Hardware reported a failed UPDATE.
    Fault,
}

/// One axis in DRM mode coordinates, measured from the first active pixel or line.
#[derive(Clone, Copy, Debug)]
pub struct Axis {
    /// Visible pixels or lines.
    pub active: u32,
    /// First sync position.
    pub sync_start: u32,
    /// First position after the sync pulse.
    pub sync_end: u32,
    /// Active plus blanking.
    pub total: u32,
    /// True for positive sync polarity.
    pub positive: bool,
}

impl Axis {
    fn valid(self) -> bool {
        (1..=8192).contains(&self.active)
            && self.active < self.sync_start
            && self.sync_start < self.sync_end
            && self.sync_end < self.total
            && self.total < 1 << 15
    }
}

/// A mode within the supplied sink and transmitter pixel rate limit.
/// DP stream bandwidth and trained lane state require separate checks.
#[derive(Clone, Copy, Debug)]
pub struct Raster {
    h: Axis,
    v: Axis,
    hz: u32,
}

impl Raster {
    /// Accept progressive separate-sync modes only. The caller must reject
    /// interlace, double-scan and pixel repetition before converting to axes.
    pub fn new(h: Axis, v: Axis, hz: u32, limit_hz: u32) -> Result<Self, Error> {
        if !h.valid() || !v.valid() {
            return Err(Error::Timing);
        }
        if hz == 0 || hz > limit_hz || hz >= 1 << 31 {
            return Err(Error::Clock);
        }
        Ok(Self { h, v, hz })
    }
}

/// Single-stream route using a physical head and window and an RM-assigned SOR.
#[derive(Clone, Copy, Debug)]
pub struct Output {
    mode: Raster,
    display: u32,
    sor: u32,
    protocol: u32,
    head: u32,
    window: u32,
}

const fn method(addr: u32) -> u32 {
    (1 << 18) | addr
}

const fn pair(x: u32, y: u32) -> u32 {
    x | (y << 16)
}

/// Per-head dynamic output attributes (10-bit pixel depth & VRR stall-lock).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HeadAttrs {
    /// Output 10-bit per channel RGB (`BPP_30_444 = 5`) instead of 8-bit (`BPP_24_444 = 4`).
    pub bpc10: bool,
    /// Enable Variable Refresh Rate (`HEAD_SET_STALL_LOCK` one-shot mode).
    pub vrr_enabled: bool,
}

impl Output {
    /// Indices must already be reserved from the device's available resources.
    /// The display ID is a one-hot mask, independent of SOR and connector index.
    pub fn new(
        mode: Raster,
        display: u32,
        sor: u32,
        protocol: u32,
        head: u32,
        window: u32,
    ) -> Result<Self, Error> {
        if !display.is_power_of_two()
            || sor >= 4
            || !matches!(protocol, 1 | 2 | 5 | 8 | 9)
            || head >= 8
            || window >= 32
        {
            return Err(Error::Route);
        }
        Ok(Self {
            mode,
            display,
            sor,
            protocol,
            head,
            window,
        })
    }

    /// Set up the inactive head with default 8-bit SDR non-VRR attributes.
    pub fn head_setup(self, olut: Option<u32>) -> [u32; 60] {
        self.head_setup_with(olut, HeadAttrs::default())
    }

    /// Set up the inactive head with explicit 10-bit/VRR attributes.
    /// C67D measures from the leading sync edge, with inclusive sync and blank
    /// endpoints. Viewport remains unscaled.
    pub fn head_setup_with(self, olut: Option<u32>, attrs: HeadAttrs) -> [u32; 60] {
        let Raster { h, v, hz } = self.mode;
        let x = h.total - h.sync_start;
        let y = v.total - v.sync_start;
        let size = pair(h.active, v.active);
        let polarity = u32::from(!h.positive) << 2 | u32::from(!v.positive) << 3;
        // NVC67D_HEAD_SET_CONTROL_OUTPUT_RESOURCE_PIXEL_DEPTH: 4=BPP_24_444, 5=BPP_30_444.
        let depth_bits = if attrs.bpc10 { 0x50 } else { 0x40 };
        // NVC67D_HEAD_SET_STALL_LOCK: ENABLE_TRUE (bit 0) | MODE_ONE_SHOT (bit 2).
        let stall_lock = if attrs.vrr_enabled { 0x5 } else { 0 };
        let (olut_ctrl, olut_scale, olut_ctx, head_bounds) = match olut {
            Some(ctx) => (
                (1029u32 << 8) | (2u32 << 2) | 1, // SIZE=1029 | MODE=DIRECT10 | INTERPOLATE=ENABLE
                0xffff_ffff,
                ctx,
                4096 | 16 | 2, // OUTPUT_SCALER_TAPS_2 | OLUT_ALLOWED_TRUE | CURSOR_USAGE_W64_H64
            ),
            None => (0, 0, 0, 4096),
        };
        let m = |offset| method(0x2000 + self.head * 0x400 + offset);
        #[rustfmt::skip]
        let words = [
            m(0x064), pair(h.total, v.total),
            m(0x068), pair(h.sync_end - h.sync_start - 1, v.sync_end - v.sync_start - 1),
            m(0x06c), pair(x - 1, y - 1),
            m(0x070), pair(h.active + x - 1, v.active + y - 1),
            m(0x218), pair(y, v.sync_start - v.active),
            m(0x00c), hz, m(0x01c), 0, m(0x028), hz,
            m(0x2d0), 0, m(0x364), 0,
            m(0x000), 0, m(0x004), 0xfc00_0001 | depth_bits | polarity,
            m(0x008), 0, m(0x014), 17, m(0x020), self.display, m(0x024), 0,
            m(0x048), 0, m(0x04c), size, m(0x058), size, m(0x05c), 0,
            m(0x09c), 0xcf,
            m(0x240), 0,
            m(0x280), olut_ctrl, m(0x284), olut_scale, m(0x288), olut_ctx, m(0x28c), 0,
            m(0x29c), 0,
            m(0x030), head_bounds, m(0x034), stall_lock, m(0x02c), 0x0400_0400,
        ];
        words
    }

    /// Declare 1:1 primary usage before creating the window channel.
    pub fn usage(self) -> [u32; 6] {
        let base = 0x1000 + self.window * 128;
        [
            method(base + 4),
            4,
            method(base + 12),
            0x0400_0400,
            method(base + 16),
            // MAX_PIXELS_FETCHED_PER_LINE | ILUT_ALLOWED_TRUE (1<<16) | INPUT_SCALER_TAPS_2 (1<<20)
            self.mode.h.active | 0x11_0000,
        ]
    }
}

/// One core UPDATE phase. Wait for FINISHED before advancing to the next.
/// Phases with a window interlock need matching C67E UPDATEs before waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// Set window ownership on inactive heads.
    Bind,
    /// Route trained outputs to their owners.
    Route,
    /// Arm primary planes with the interlocked window UPDATEs.
    Enable,
    /// Detach the plane surfaces, keeping the SOR routed until completion.
    Disable,
    /// Disconnect SORs after the windows are idle.
    Unroute,
}

/// Validated single-stream routes. No two may own the same hardware resource.
pub struct Commit<'a> {
    outputs: &'a [Output],
    windows: u32,
}

impl<'a> Commit<'a> {
    /// Validate all interlocks before publishing any packet.
    pub fn new(outputs: &'a [Output]) -> Result<Self, Error> {
        if outputs.is_empty() || outputs.len() > 4 {
            return Err(Error::Conflict);
        }
        let (mut displays, mut heads, mut sors, mut windows) = (0, 0, 0, 0);
        for o in outputs {
            if displays & o.display != 0
                || heads & (1 << o.head) != 0
                || sors & (1 << o.sor) != 0
                || windows & (1 << o.window) != 0
            {
                return Err(Error::Conflict);
            }
            displays |= o.display;
            heads |= 1 << o.head;
            sors |= 1 << o.sor;
            windows |= 1 << o.window;
        }
        Ok(Self { outputs, windows })
    }

    /// Pass this same mask to each C67E primary or disable packet.
    pub fn windows(&self) -> u32 {
        self.windows
    }

    /// Encode into caller-provided storage. At most four SORs, each using two
    /// route words and six usage words, followed by one eleven-word UPDATE.
    pub fn encode<'b>(
        &self,
        phase: Phase,
        notifier: u32,
        slot: u32,
        words: &'b mut [u32; 43],
    ) -> Result<&'b [u32], Error> {
        let mask = if matches!(phase, Phase::Enable | Phase::Disable) {
            self.windows
        } else {
            0
        };
        let update = update(notifier, slot, mask)?;
        let mut n = 0;
        for o in self.outputs {
            let route = match phase {
                Phase::Bind => [method(0x1000 + o.window * 128), o.head],
                _ => {
                    let owner = if phase == Phase::Unroute {
                        0
                    } else {
                        (1 << o.head) | (o.protocol << 8)
                    };
                    [method(0x300 + o.sor * 32), owner]
                }
            };
            words[n..n + 2].copy_from_slice(&route);
            n += 2;
            if phase == Phase::Enable {
                words[n..n + 6].copy_from_slice(&o.usage());
                n += 6;
            }
        }
        words[n..n + 11].copy_from_slice(&update);
        Ok(&words[..n + 11])
    }
}

/// No-op probe to verify core GET progression before binding outputs.
pub const PROBE: [u32; 3] = [0x6000_0001, 0, 0];

/// Core notification with optional interlocks. Use zero windows for a probe.
pub fn update(notifier: u32, slot: u32, windows: u32) -> Result<[u32; 11], Error> {
    if notifier == 0 || slot > 4080 || slot & 15 != 0 {
        return Err(Error::Notifier);
    }
    Ok([
        0x6000_0001,
        method(0x208),
        notifier,
        method(0x20c),
        0x1000 | slot,
        method(0x218),
        0,
        method(0x21c),
        windows,
        method(0x200),
        1,
    ])
}

/// Core UPDATE requires FINISHED. Neither GET nor BEGUN implies completion.
pub fn finished(status: u32) -> Result<bool, Error> {
    match status >> 30 {
        2 => Ok(true),
        3 => Err(Error::Fault),
        _ => Ok(false),
    }
}

/// Enable 64x64 premultiplied ARGB8888 hardware cursor on `head` via C67D core channel.
pub fn cursor_enable(head: u32, context: u32, notifier: u32, slot: u32) -> Result<[u32; 22], Error> {
    if head >= 8 || context == 0 {
        return Err(Error::Route);
    }
    let upd = update(notifier, slot, 0)?;
    let m = |offset| method(0x2000 + head * 0x400 + offset);
    // ENABLE(bit31) | W64_H64(1 << 8) | A8R8G8B8(0xcf), hotspot (0, 0).
    let ctrl = (1u32 << 31) | (1u32 << 8) | 0xcf;
    // K1=255 | CURSOR_COLOR_FACTOR_K1(2<<8) | VIEWPORT_NEG_K1_TIMES_SRC(7<<12) | BLEND(0<<16).
    let comp = 255u32 | (2u32 << 8) | (7u32 << 12);
    let mut words = [0u32; 22];
    words[..11].copy_from_slice(&[
        0x6000_0001,
        m(0x098), 0,
        m(0x09c), ctrl,
        m(0x0a0), comp,
        m(0x088), context,
        m(0x090), 0,
    ]);
    words[11..].copy_from_slice(&upd);
    Ok(words)
}

/// Disable hardware cursor on `head` via C67D core channel.
pub fn cursor_disable(head: u32, notifier: u32, slot: u32) -> Result<[u32; 16], Error> {
    if head >= 8 {
        return Err(Error::Route);
    }
    let upd = update(notifier, slot, 0)?;
    let m = |offset| method(0x2000 + head * 0x400 + offset);
    let mut words = [0u32; 16];
    // Preserve FORMAT=A8R8G8B8 (0xcf) with ENABLE=DISABLE per NVC67D / R615.
    words[..5].copy_from_slice(&[0x6000_0001, m(0x09c), 0xcf, m(0x088), 0]);
    words[5..].copy_from_slice(&upd);
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Axis = Axis {
        active: 1920,
        sync_start: 2008,
        sync_end: 2052,
        total: 2200,
        positive: true,
    };
    const V: Axis = Axis {
        active: 1080,
        sync_start: 1084,
        sync_end: 1089,
        total: 1125,
        positive: true,
    };
    const RATE: u32 = 148_500_000;

    #[test]
    fn rejects_bad_intervals_and_frequency() {
        for axis in [
            Axis { active: 0, ..H },
            Axis {
                active: 8193,
                sync_start: 8194,
                sync_end: 8195,
                total: 8196,
                ..H
            },
            Axis {
                sync_start: H.active,
                ..H
            },
            Axis {
                sync_end: H.sync_start,
                ..H
            },
            Axis {
                sync_end: H.total,
                ..H
            },
            Axis { total: 32768, ..H },
            Axis {
                total: u32::MAX,
                ..H
            },
        ] {
            assert_eq!(Raster::new(axis, V, RATE, RATE).unwrap_err(), Error::Timing);
            assert_eq!(Raster::new(H, axis, RATE, RATE).unwrap_err(), Error::Timing);
        }
        for (hz, limit) in [(0, RATE), (RATE, RATE - 1), (1 << 31, u32::MAX)] {
            assert_eq!(Raster::new(H, V, hz, limit).unwrap_err(), Error::Clock);
        }
    }

    #[test]
    fn checks_routes_before_encoding() {
        let mode = Raster::new(H, V, RATE, RATE).unwrap();
        for args in [
            (0, 0, 1, 0, 0),
            (3, 0, 1, 0, 0),
            (1, 4, 1, 0, 0),
            (1, 1, 0, 0, 0),
            (1, 1, 3, 0, 0),
            (1, 1, 8, 8, 0),
            (1, 1, 9, 0, 32),
        ] {
            assert_eq!(
                Output::new(mode, args.0, args.1, args.2, args.3, args.4).unwrap_err(),
                Error::Route
            );
        }
        let first = Output::new(mode, 1, 0, 8, 0, 0).unwrap();
        let other = Output::new(mode, 2, 1, 9, 1, 1).unwrap();
        assert!(Commit::new(&[]).is_err());
        for conflict in [
            Output {
                display: 1,
                ..other
            },
            Output { sor: 0, ..other },
            Output { head: 0, ..other },
            Output { window: 0, ..other },
        ] {
            assert!(matches!(
                Commit::new(&[first, conflict]),
                Err(Error::Conflict)
            ));
        }
        let routes = [first, other];
        let commit = Commit::new(&routes).unwrap();
        let mut scratch = [42; 43];
        for (notifier, slot) in [(0, 0), (9, 1), (9, 4096)] {
            assert_eq!(
                commit.encode(Phase::Enable, notifier, slot, &mut scratch),
                Err(Error::Notifier)
            );
            assert_eq!(scratch, [42; 43]);
        }
    }

    #[test]
    fn cursor_packets_target_head_registers() {
        assert_eq!(cursor_enable(8, 1, 9, 112), Err(Error::Route));
        assert_eq!(cursor_enable(0, 0, 9, 112), Err(Error::Route));
        let en = cursor_enable(1, 0xc2400002, 0xc1001002, 128).unwrap();
        assert_eq!(en[0], 0x6000_0001);
        assert_eq!(en[3], method(0x249c));
        assert_eq!(en[4], (1 << 31) | (1 << 8) | 0xcf);
        assert_eq!(en[5], method(0x24a0));
        assert_eq!(en[6], 255 | (2 << 8) | (7 << 12));
        assert_eq!(en[7], method(0x2488));
        assert_eq!(en[8], 0xc2400002);
        let dis = cursor_disable(1, 0xc1001002, 128).unwrap();
        assert_eq!(dis[0], 0x6000_0001);
        assert_eq!(dis[1], method(0x249c));
        assert_eq!(dis[2], 0xcf);
        let mode = Raster::new(H, V, RATE, RATE).unwrap();
        let out = Output::new(mode, 1, 0, 8, 1, 1).unwrap();
        let setup = out.head_setup(Some(0xc240_0021));
        assert!(setup.windows(2).any(|w| w == [method(0x2680), (1029 << 8) | 9]));
        assert!(setup.windows(2).any(|w| w == [method(0x2684), 0xffff_ffff]));
        assert!(setup.windows(2).any(|w| w == [method(0x2688), 0xc240_0021]));
        assert!(setup.windows(2).any(|w| w == [method(0x2430), 4096 | 16 | 2]));
        let usage = out.usage();
        assert_eq!(usage[5], 1920 | 0x11_0000);
    }

    #[test]
    fn head_attrs_select_10bit_bpp_and_vrr_stall_lock() {
        let mode = Raster::new(H, V, RATE, RATE).unwrap();
        let out = Output::new(mode, 1, 0, 1, 0, 0).unwrap();
        let sdr = out.head_setup_with(None, HeadAttrs::default());
        assert!(sdr.windows(2).any(|w| w == [method(0x2004), 0xfc00_0041]));
        assert!(sdr.windows(2).any(|w| w == [method(0x2034), 0]));
        let hdr_vrr = out.head_setup_with(
            None,
            HeadAttrs {
                bpc10: true,
                vrr_enabled: true,
            },
        );
        assert!(hdr_vrr.windows(2).any(|w| w == [method(0x2004), 0xfc00_0051]));
        assert!(hdr_vrr.windows(2).any(|w| w == [method(0x2034), 0x5]));
    }
}
