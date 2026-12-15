//! Progressive timing encoding for the admitted MTL/ARL display engine.
//! Register contract: Linux v6.18 intel_display_regs.h and
//! intel_display.c::intel_set_transcoder_timings (Intel MIT).
//! This is scalar validation, not MMIO authority or a complete modeset.
#![forbid(unsafe_code)]
use aluminos_display::edid::Timing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Clock, Horizontal, Vertical }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe { A, B }

impl Pipe {
    /// Display Engine Fuse Status uses non-consecutive disable bits.
    pub fn available(dfsm:u32)->impl Iterator<Item=Self> {
        [(Self::A,30),(Self::B,21)].into_iter()
            .filter_map(move |(pipe,disable)| (dfsm & (1 << disable)==0).then_some(pipe))
    }
    pub const fn index(self) -> u32 { self.offset()/0x1000 }
    pub const fn offset(self) -> u32 {
        match self { Self::A => 0, Self::B => 0x1000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings {
    pixel_clock_hz: u32,
    htotal: u32,
    hsync: u32,
    vtotal: u32,
    vblank: u32,
    vsync: u32,
    source: u32,
    sync_flags: u32,
}

fn axis(active: u32, start: u32, end: u32, total: u32) -> bool {
    active > 0 && active < start && start < end && end <= total && total <= 65536
}
fn pair(low: u32, high: u32) -> u32 { (low - 1) | ((high - 1) << 16) }

impl Timings {
    /// PIPE_LINETIME is a nine-bit count in eighths of a microsecond.
    pub fn line_time(self) -> Option<u32> {
        let pixels = u64::from((self.htotal >> 16) + 1);
        let ticks = (pixels * 8_000_000).div_ceil(u64::from(self.pixel_clock_hz));
        (ticks <= 0x1ff).then_some(ticks as u32)
    }

    /// Display 14 linear XRGB plane, in 512-byte DDB blocks. Admission
    /// includes the ten percent DDB headroom required for a linear surface.
    pub fn linear_watermark(self, latency_us:u32, allocation:u32)->Option<u32> {
        if latency_us==0 {return None;}
        let width=u64::from((self.source>>16)+1);
        let line_blocks=(width*4).div_ceil(512)+1;
        let line_period=u64::from((self.htotal>>16)+1)*1_000_000;
        let rate=u64::from(self.pixel_clock_hz);
        let clocks=u64::from(latency_us)*rate;
        let (blocks,lines)=if u64::from(latency_us)>=line_period.div_ceil(rate) {
            let lines=clocks.div_ceil(line_period);
            (lines*line_blocks+1,lines)
        } else {
            let selected=clocks*4+512_000_000;
            ((selected.div_ceil(512_000_000)+1).max(line_blocks),
             selected.div_ceil(512_000_000*line_blocks))
        };
        if blocks+blocks.div_ceil(10)>u64::from(allocation) || lines>0x1fff || blocks>0x1fff {return None;}
        Some((1<<31)|((lines as u32)<<14)|blocks as u32)
    }

    /// Display 14 uncompressed Tile4 XRGB8888. The fetch unit reads four
    /// scanlines together. Reserve one additional complete group beyond the
    /// rounded latency window, as required during memory clock transitions.
    pub fn tile4_watermark(self, latency_us:u32, allocation:u32)->Option<u32> {
        if latency_us==0 {return None;}
        let width=u64::from((self.source>>16)+1);
        let group_blocks=(width*4*4).div_ceil(512)+1;
        let line_period=u64::from((self.htotal>>16)+1)*1_000_000;
        let lines=(u64::from(latency_us)*u64::from(self.pixel_clock_hz)).div_ceil(line_period).max(4);
        if lines>0x1fff {return None;}
        let blocks=(lines*group_blocks).div_ceil(4)+1;
        let required=(lines.div_ceil(4)+1)*group_blocks;
        if required>u64::from(allocation) || blocks>0x1fff {return None;}
        Some((1<<31)|((lines as u32)<<14)|blocks as u32)
    }


    /// Timing is the shared EDID parser's progressive, separate-sync contract.
    /// Clock/PHY capability and sync polarity must be admitted separately before
    /// applying this plan. No fixed monitor identity or resolution is assumed.
    pub fn new(mode: Timing) -> Result<Self, Error> {
        if mode.pixel_clock_hz == 0 { return Err(Error::Clock); }
        if !axis(mode.width, mode.hsync_start, mode.hsync_end, mode.htotal) {
            return Err(Error::Horizontal);
        }
        if !axis(mode.height, mode.vsync_start, mode.vsync_end, mode.vtotal) {
            return Err(Error::Vertical);
        }
        Ok(Self {
            pixel_clock_hz: mode.pixel_clock_hz,
            htotal: pair(mode.width, mode.htotal),
            hsync: pair(mode.hsync_start, mode.hsync_end),
            vtotal: pair(mode.height, mode.vtotal),
            // ADL+ ignores VBLANK_START. Context latency supplies the offset
            // from active height instead (zero for an unscaled EDID timing).
            vblank: pair(1, mode.vtotal),
            vsync: pair(mode.vsync_start, mode.vsync_end),
            source: pair(mode.height, mode.width),
            sync_flags: ((mode.hsync_positive as u32) << 16) | ((mode.vsync_positive as u32) << 17),
        })
    }

    pub fn hdmi_b_function(self) -> u32 {
        (1 << 31) | (2 << 27) | self.sync_flags | (3 << 1)
    }

    /// Caller must own the selected pipe and hold its transcoder disabled while
    /// programming. These writes neither enable the pipe nor publish a plane.
    pub fn registers(self, pipe: Pipe) -> [(u32, u32); 9] {
        [(0x6007c, 0), (0x60028, 0),
         (0x60000, self.htotal), (0x60004, self.htotal), (0x60008, self.hsync),
         (0x6000c, self.vtotal), (0x60010, self.vblank), (0x60014, self.vsync),
         (0x6001c, self.source)].map(|(register, value)| (register + pipe.offset(), value))
    }
}

/// C10 TMDS feedback and output dividers for 8-bit RGB, using the 38.4 MHz
/// reference measured on the qualified board. Frequency units are Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TmdsDividers {
    pub tx_shift: u8,
    pub multiplier: u16,
    pub quotient: u16,
    pub remainder: u16,
}

impl TmdsDividers {
    pub fn for_clock(pixel_hz: u32) -> Option<Self> {
        const REFERENCE: u64 = 38_400_000;
        let serial_hz = u64::from(pixel_hz) * 10;
        if !(250_000_000..=6_000_000_000).contains(&serial_hz) { return None; }
        let tx_shift = (9_999_999_800u64 / serial_hz).ilog2() as u8;
        let vco = (serial_hz << tx_shift) / 2;
        let fraction = ((vco % REFERENCE) << 32) / REFERENCE;
        let remainder = fraction as u16;
        Some(Self {
            tx_shift,
            multiplier: ((vco / REFERENCE - 16) * 2) as u16,
            quotient: (fraction >> 16) as u16,
            remainder: remainder - (remainder >> 15),
        })
    }
}

impl TmdsDividers {
    /// Fill digital feedback fields in the 20-byte C10 PLL image. The analog
    /// range and charge-pump fields are supplied by the PHY tuning calculation.
    pub fn encode_feedback(&self, pll: &mut [u8; 20]) {
        let fractional = self.quotient != 0 || self.remainder != 0;
        pll[0] = (pll[0] & 0xc0) | 4 | if fractional { 0x30 } else { 0 };
        pll[2..4].copy_from_slice(&self.multiplier.to_le_bytes());
        pll[8] = 0x20;
        pll[9..11].copy_from_slice(&u16::MAX.to_le_bytes());
        pll[11..13].copy_from_slice(&self.quotient.to_le_bytes());
        pll[13..15].copy_from_slice(&self.remainder.to_le_bytes());
        pll[15] = 8 | self.tx_shift;
    }
}

// SPDX-License-Identifier: MIT
// PLL tuning tables from Linux v6.18 intel_cx0_phy.c, Copyright Intel Corporation.
#[derive(Debug, PartialEq, Eq)]
pub struct HdmiPll {
    pub clock_khz: u32,
    pub pll: [u8; 20],
    pub cmn: u8,
    pub tx: u8,
}

impl HdmiPll {
    pub fn verify(&self, snapshot: &[u8; 22]) -> Result<(), (u16, u8, u8)> {
        let registers = (0xc00..0xc14).chain([0xc20, 0xc30]);
        let expected = self.pll.into_iter().chain([self.cmn, self.tx]);
        for ((address, expected), &observed) in registers.zip(expected).zip(snapshot) {
            if observed != expected {
                return Err((address, expected, observed));
            }
        }
        Ok(())
    }


    /// Use only an exact 8-bit RGB TMDS clock from the monitor's detailed modes.
    pub fn for_timing(mode: Timing) -> Option<Self> {
        Timings::new(mode).ok()?;
        let pll = match mode.pixel_clock_hz {
            74250000 => [0xf4, 0x0, 0x7a, 0x0, 0x0, 0x0, 0x0, 0x0, 0x20, 0x1, 0x0, 0x0, 0x58, 0x0, 0x0, 0xb, 0x6, 0xf, 0x85, 0x23],
            148500000 => [0xf4, 0x0, 0x7a, 0x0, 0x0, 0x0, 0x0, 0x0, 0x20, 0x1, 0x0, 0x0, 0x58, 0x0, 0x0, 0xa, 0x6, 0xf, 0x85, 0x23],
            // 8 bpc TMDS, 3.2964 GHz VCO. Intel's bracketing 162 and
            // 167 MHz C10 presets share the VCO range and charge-pump
            // settings. Compute the feedback for the exact EDID clock.
            164_820_000 => {
                let mut image = [0; 20];
                image[0] = 0x80;
                image[16..].copy_from_slice(&[8, 0x8f, 0x84, 0x23]);
                TmdsDividers::for_clock(mode.pixel_clock_hz)?.encode_feedback(&mut image);
                image
            }
            _ => return None,
        };
        Some(Self { clock_khz: mode.pixel_clock_hz / 1000, pll, cmn: 1, tx: 0x10 })
    }
}

/// Candidates are in monitor preference order. Only select a mode that the
/// retained surface, line-time register and PHY can all drive.
pub fn select_mode(modes: impl IntoIterator<Item = Timing>) -> Option<(Timing, Timings, HdmiPll)> {
    modes.into_iter().find_map(|mode| {
        let timings = Timings::new(mode).ok()?;
        if !timings.fits_scanout() || timings.line_time().is_none() { return None; }
        Some((mode, timings, HdmiPll::for_timing(mode)?))
    })
}

/// Complete SST stream and linear framebuffer requirements for an EDID mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpMode {
    pub mode: Timing,
    pub timings: Timings,
    pub stream_m_n: [u32; 4],
    pub pitch: u32,
    pub bytes: usize,
}

impl DpMode {
    pub fn new(mode: Timing, link: aluminos_display::displayport::Link) -> Option<Self> {
        let timings = Timings::new(mode).ok()?;
        timings.line_time()?;
        let stream_m_n = link.stream_m_n(mode.pixel_clock_hz, 8)?;
        let (_, pitch) = timings.linear_plane(usize::MAX)?;
        let bytes = (pitch as usize).checked_mul(mode.height as usize)?;
        Some(Self { mode, timings, stream_m_n, pitch, bytes })
    }
}

/// Prefer native resolution, then the refresh closest to the requested rate.
/// With no refresh preference choose the fastest admitted timing.
pub fn dp_modes(modes: impl IntoIterator<Item=Timing>, preferred: Option<Timing>,
                link: aluminos_display::displayport::Link, refresh_millihz: Option<u32>) -> alloc::vec::Vec<DpMode> {
    let mut result = alloc::vec::Vec::new();
    for mode in modes {
        if let Some(plan) = DpMode::new(mode, link) {
            if !result.contains(&plan) { result.push(plan); }
        }
    }
    result.sort_by_key(|plan| {
        let mode = plan.mode;
        core::cmp::Reverse((
            preferred.is_some_and(|m| (m.width, m.height) == (mode.width, mode.height)),
            u64::from(mode.width) * u64::from(mode.height),
            core::cmp::Reverse(refresh_millihz.map(|target| target.abs_diff(mode.refresh_millihz().unwrap_or(0)))),
            mode.refresh_millihz(),
        ))
    });
    result
}

// First linear XRGB8888 surface for the qualified HDMI panel. The boot GGTT
// installer validates its full interval against every retained GuC allocation.
pub const CURSOR_GGTT: u32 = 0x0750_0000;
pub const CURSOR_BYTES: usize = 64 * 64 * 4;
pub const SCANOUT_GGTT: u32 = 0x0800_0000;
pub const SECOND_SCANOUT_GGTT: u32 = 0x0900_0000;
pub const SCANOUT_WIDTH: usize = 1920;
pub const SCANOUT_HEIGHT: usize = 1280;
pub const SCANOUT_PITCH: usize = SCANOUT_WIDTH * 4;
pub const SCANOUT_BYTES: usize = SCANOUT_PITCH * SCANOUT_HEIGHT;

impl Timings {
    /// Plane size register and byte stride for a linear XRGB8888 buffer.
    pub fn linear_plane(self, capacity: usize) -> Option<(u32, u32)> {
        let width = (self.source >> 16) + 1;
        let height = (self.source & 0xffff) + 1;
        let pitch = (width * 4).next_multiple_of(64);
        if pitch / 64 > 0xfff || u64::from(pitch) * u64::from(height) > capacity as u64 {
            return None;
        }
        Some((((height - 1) << 16) | (width - 1), pitch))
    }

    pub fn fits_scanout(self) -> bool {
        self.source == pair(SCANOUT_HEIGHT as u32, SCANOUT_WIDTH as u32)
    }
}

/// Populate a 64x64 premultiplied ARGB8888 hardware cursor bitmap (crisp arrow
/// with black outline, tip at (0,0), sized for HiDPI displays).
pub fn initialize_cursor(bytes: &mut [u8]) {
    assert_eq!(bytes.len(), CURSOR_BYTES);
    bytes.fill(0);
    // Arrow polygon: tip at (0, 0), left edge x=0 for y in 0..32,
    // hypotenuse x <= y * 22 / 32, notch cut out below y=22 for x > (y-18)*2.
    let inside = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || y >= 32 || x >= 24 {
            return false;
        }
        if x * 32 > y * 22 {
            return false;
        }
        if y < 22 {
            return true;
        }
        // Bottom-left ear and diagonal tail.
        let left_ear = x <= (31 - y) && y <= 30;
        let tail = x >= 6 + (y - 22) / 2 && x <= 12 + (y - 22) / 2 && y <= 31;
        left_ear || tail
    };
    for y in 0..64i32 {
        for x in 0..64i32 {
            let color: u32 = if inside(x, y) {
                let border = !inside(x - 1, y)
                    || !inside(x + 1, y)
                    || !inside(x, y - 1)
                    || !inside(x, y + 1);
                if border { 0xff10_1010 } else { 0xffff_ffff }
            } else {
                0
            };
            let off = ((y as usize) * 64 + (x as usize)) * 4;
            bytes[off..off + 4].copy_from_slice(&color.to_le_bytes());
        }
    }
}

/// Four vertical bands and a white border make channel order, clipping and
/// orientation visible when plane 1A starts fetching this surface.
pub fn initialize_scanout(bytes: &mut [u8], horizontal: bool) {
    assert_eq!(bytes.len(), SCANOUT_BYTES);
    for (y, row) in bytes.chunks_exact_mut(SCANOUT_PITCH).enumerate() {
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let color: u32 = if y == 0 || y + 1 == SCANOUT_HEIGHT || x == 0 || x + 1 == SCANOUT_WIDTH {
                0xffffff
            } else {
                let band = if horizontal { y * 4 / SCANOUT_HEIGHT } else { x * 4 / SCANOUT_WIDTH };
                [0xcc0000, 0x00cc00, 0x0000cc, 0x303030][band]
            };
            pixel.copy_from_slice(&color.to_le_bytes());
        }
    }
}

/// Expand the completed 96x64 ANV qualification frame to the native panel.
pub fn expand_anv_frame(rgba: &[u8], output: &mut [u8]) {
    assert_eq!(rgba.len(), 96 * 64 * 4);
    assert_eq!(output.len(), SCANOUT_BYTES);
    for (y, row) in output.chunks_exact_mut(SCANOUT_PITCH).enumerate() {
        for (x, dst) in row.chunks_exact_mut(4).enumerate() {
            let index = ((y / 20) * 96 + x / 20) * 4;
            dst.copy_from_slice(&[rgba[index+2], rgba[index+1], rgba[index], 0]);
        }
    }
}
