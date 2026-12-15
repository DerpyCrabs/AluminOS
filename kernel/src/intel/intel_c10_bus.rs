//! MTL/ARL DDI B C10 message bus. Register contract: Intel Linux v6.18
//! intel_cx0_phy.c / intel_cx0_phy_regs.h (MIT, Copyright Intel Corporation).
//! The caller holds the exclusive PCI owner and a display power lease.
#![forbid(unsafe_code)]
use super::{intel_display_power::Power, intel_guc_upload::Bus};

const PENDING: u32 = 1 << 31;
const RESET: u32 = 1 << 15;
const READY: u32 = 1 << 31;
const ERROR: u32 = 1 << 15;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Io(E), Unavailable(u32), Clock, Timeout { register: u32, mask: u32, expected: u32, observed: u32 }, Response(u32), Readback { address: u16, expected: u8, observed: u8 }, Address, Active, CoreClock,
}

/// Each pipe latches the display's microsecond counter at the start of vblank.
/// Sample both registers within one frame, as in i915 intel_vblank.c.
pub fn frame_timestamp_ns<B: Bus>(bus: &mut B, pipe: super::intel_display_timing::Pipe) -> Result<u64, Error<B::Fault>> {
    let frame_register = 0x70048 + pipe.offset();
    const COUNTER: u32 = 0x44070;
    for _ in 0..8 {
        let frame = bus.read(frame_register).map_err(Error::Io)?;
        let counter = bus.read(COUNTER).map_err(Error::Io)?;
        let now = bus.now_ns();
        if bus.read(frame_register).map_err(Error::Io)? == frame {
            let age_ns = u64::from(counter.wrapping_sub(frame)) * 1000;
            return now.checked_sub(age_ns).ok_or(Error::Clock);
        }
    }
    Err(Error::Clock)
}

/// Borrowing the lease prevents releasing display power during a transaction.
/// This transport is deliberately limited to the qualified DDI B route.
pub struct Phy<'a, B> { bus: &'a mut B, _power: &'a Power, state:PhyState }

#[derive(Default)]
pub struct PhyState { requested_pll:bool, requested_d2d:bool, requested_port:bool, transcoder_clock:bool, transcoder_running:bool, primary_armed:bool, layout:PlaneLayout, pitch:u32, width:u32, height:u32, src_width:u32, src_height:u32, rgbx:bool, scaler_active:bool, minimal_ddb:bool, normal_ddb:u32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneSurface {
    pub width: u32,
    pub height: u32,
    pub rgbx: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScalerRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalerPlan {
    Native,
    Scaled(ScalerRect),
}

/// Aspect-preserving upscale plan for Intel Display 14 Pipe Scaler 1.
/// Upscaling keeps the vertical/horizontal downscale ratio at 1.0, requiring
/// no extra CDCLK or watermark margin beyond the native pipe configuration.
pub fn aspect_fit(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Option<ScalerPlan> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    if src_w == dst_w && src_h == dst_h {
        return Some(ScalerPlan::Native);
    }
    if src_w < 8 || src_h < 8 || src_w > dst_w || src_h > dst_h || src_w > 4096 || dst_w > 5120 || src_h > 4096 {
        return None;
    }
    let lhs = u64::from(src_w) * u64::from(dst_h);
    let rhs = u64::from(dst_w) * u64::from(src_h);
    let (win_w, win_h) = if lhs >= rhs {
        let h = ((u64::from(dst_w) * u64::from(src_h) + u64::from(src_w) / 2) / u64::from(src_w)) as u32;
        (dst_w, h.clamp(src_h, dst_h))
    } else {
        let w = ((u64::from(dst_h) * u64::from(src_w) + u64::from(src_h) / 2) / u64::from(src_h)) as u32;
        (w.clamp(src_w, dst_w), dst_h)
    };
    Some(ScalerPlan::Scaled(ScalerRect {
        x: (dst_w - win_w) / 2,
        y: (dst_h - win_h) / 2,
        width: win_w,
        height: win_h,
    }))
}

/// Program Display 13/14 `PIPE_CHICKEN` workarounds for `pipe`:
/// - bit 30: `UNDERRUN_RECOVERY_DISABLE_ADLP` (required disabled on Display 13+)
/// - bit 15: `PIXEL_ROUNDING_TRUNC_FB_PASSTHRU` (WA #1605353570)
/// - bit 7: `PER_PIXEL_ALPHA_BYPASS_EN` (WA #1153)
pub fn configure_pipe_chicken<B: Bus>(
    bus: &mut B,
    pipe: super::intel_display_timing::Pipe,
) -> Result<(), Error<B::Fault>> {
    let reg = 0x70038 + pipe.offset();
    let old = bus.read(reg).map_err(Error::Io)?;
    if old == u32::MAX {
        return Err(Error::Unavailable(reg));
    }
    const BITS: u32 = (1 << 30) | (1 << 15) | (1 << 7);
    bus.write(reg, old | BITS).map_err(Error::Io)
}

/// Program Display 13/14 `PIPE_MISC2` scaler bubble counter (`bits 31:24`):
/// `0x50` when any pipe scaler is enabled, `0x14` when disabled (i915 `intel_display.c`).
pub fn write_pipe_misc2_bubble<B: Bus>(
    bus: &mut B,
    pipe: super::intel_display_timing::Pipe,
    scaler_enabled: bool,
) -> Result<(), Error<B::Fault>> {
    let reg = 0x7002c + pipe.offset();
    let old = bus.read(reg).map_err(Error::Io)?;
    if old == u32::MAX {
        return Err(Error::Unavailable(reg));
    }
    let counter = if scaler_enabled { 0x50u32 << 24 } else { 0x14u32 << 24 };
    bus.write(reg, (old & 0x00ff_ffff) | counter).map_err(Error::Io)
}

/// Compute Intel Display 14 initial scaler phase (`skl_scaler_calc_phase(1, scale, false)`).
pub fn scaler_phase(src: u32, dst: u32) -> u32 {
    if src == 0 || dst == 0 {
        return 0;
    }
    let scale = ((u64::from(src) << 16) / u64::from(dst)) as i32;
    let mut phase = -0x8000 + scale / 2;
    let trip = if phase < 0 {
        phase += 0x10000;
        0u32
    } else {
        1u32
    };
    (((phase as u32) >> 2) & 0xfffe) | trip
}

/// Program or detach Intel Display 14 Pipe Scaler 1 bound to Primary Plane 1.
/// Register contract: Linux i915 skl_scaler.c / skl_scaler_regs.h (MIT).
/// Pipe scaler banks are spaced by 0x800 per pipe (distinct from 0x1000 plane stride).
pub fn write_plane_scaler<B: Bus>(
    bus: &mut B,
    pipe: super::intel_display_timing::Pipe,
    src: Option<(u32, u32)>,
    rect: Option<ScalerRect>,
) -> Result<(), Error<B::Fault>> {
    let base = pipe.index() * 0x800;
    const PS_WIN_POS_1A: u32 = 0x68170;
    const PS_WIN_SZ_1A: u32 = 0x68174;
    const PS_1A_CTRL: u32 = 0x68180;
    const PS_VPHASE_1A: u32 = 0x68188;
    const PS_HPHASE_1A: u32 = 0x68194;
    // PS_SCALER_EN (bit 31) | PS_BINDING_PLANE(0) (1 << 25) | NORMAL mode | MEDIUM filter.
    const PS_CTRL_PLANE1: u32 = (1 << 31) | (1 << 25);
    write_pipe_misc2_bubble(bus, pipe, rect.is_some())?;
    match rect {
        Some(r) => {
            let (vphase, hphase) = match src {
                Some((sw, sh)) => (scaler_phase(sh, r.height), scaler_phase(sw, r.width)),
                None => (0, 0),
            };
            bus.write(PS_1A_CTRL + base, PS_CTRL_PLANE1).map_err(Error::Io)?;
            bus.write(PS_VPHASE_1A + base, vphase).map_err(Error::Io)?;
            bus.write(PS_HPHASE_1A + base, hphase).map_err(Error::Io)?;
            bus.write(PS_WIN_POS_1A + base, (r.x << 16) | r.y).map_err(Error::Io)?;
            bus.write(PS_WIN_SZ_1A + base, (r.width << 16) | r.height).map_err(Error::Io)?;
        }
        None => {
            bus.write(PS_1A_CTRL + base, 0).map_err(Error::Io)?;
            bus.write(PS_WIN_POS_1A + base, 0).map_err(Error::Io)?;
            bus.write(PS_WIN_SZ_1A + base, 0).map_err(Error::Io)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PlaneLayout {
    #[default]
    Linear,
    Tile4,
}

impl PlaneLayout {
    /// Display 14, unscaled XRGB8888, WM0 latency below one scanline.
    /// Return WM0 and the inclusive last DDB block for async presentation.
    pub fn async_watermark(self, width: u32) -> (u32, u32) {
        let (lines, blocks, last) = match self {
            Self::Linear => {
                let blocks = (width * 4).div_ceil(512) + 1;
                (1, blocks, blocks + blocks.div_ceil(10))
            }
            Self::Tile4 => {
                let group = (width * 4 * 4).div_ceil(512) + 1;
                (4, group + 1, 2 * group)
            }
        };
        ((1 << 31) | (lines << 14) | blocks, last << 16)
    }

    /// Display 14 XRGB8888/XBGR8888 stride uses 64-byte units for linear surfaces
    /// and 128-byte tile widths for uncompressed Tile4.
    pub fn registers_with_order(self, pitch: u32, asynchronous: bool, rgbx: bool) -> Option<(u32,u32)> {
        let (unit, tiling) = match self {
            Self::Linear => (64, 0),
            Self::Tile4 => (128, 5 << 10),
        };
        let stride = pitch / unit;
        if pitch % unit != 0 || !(1..=0xfff).contains(&stride) { return None; }
        // Bit 20 is PLANE_CTL_ORDER_RGBX (0 = BGRX / B8G8R8A8, 1 = RGBX / R8G8B8A8).
        Some((0x84000000 | (u32::from(rgbx) << 20) | tiling | (u32::from(asynchronous) << 9), stride))
    }

    /// Display 14 XRGB8888 stride uses 64-byte units for linear surfaces
    /// and 128-byte tile widths for uncompressed Tile4.
    #[allow(dead_code, reason = "Shorthand exercised by host display tests")]
    pub fn registers(self, pitch: u32, asynchronous: bool) -> Option<(u32,u32)> {
        self.registers_with_order(pitch, asynchronous, false)
    }
}

impl PhyState {
    pub fn resume<'a,B:Bus>(self,bus:&'a mut B,power:&'a Power)->Phy<'a,B> {
        Phy{bus,_power:power,state:self}
    }
}

impl<'a, B: Bus> Phy<'a, B> {
    pub fn new(bus: &'a mut B, power: &'a Power) -> Result<Self, Error<B::Fault>> {
        let mut phy = PhyState::default().resume(bus,power);
        if phy.mmio(0x45504)? & ((1 << 30) | 0xb) != 0 {
            return Err(Error::Active);
        }
        // No PSR owner exists in this single-HDMI implementation. Reject an
        // inherited enabled PSR engine rather than accessing its message bus.
        for offset in [0, 0x1000, 0x2000, 0x3000] {
            for register in [0x60800 + offset, 0x60900 + offset] {
                if phy.mmio(register)? & (1 << 31) != 0 { return Err(Error::Active); }
            }
        }
        for lane in 0..2 {
            let register = 0x641d8 + lane * 4;
            let old = phy.mmio(register)?;
            phy.bus.write(register, (old & !0xffffff) | 0xa000).map_err(Error::Io)?;
        }
        Ok(phy)
    }

    /// A completed display transaction may relinquish its CPU mapping while
    /// the PHY retains power and the plane continues scanning out.
    pub(crate) fn idle_bus(&mut self) -> &mut B { self.bus }

    pub fn suspend(self)->PhyState {self.state}

    pub fn native_extent(&self) -> (u32, u32) { (self.state.width, self.state.height) }

    fn mmio(&mut self, register: u32) -> Result<u32, Error<B::Fault>> {
        let value = self.bus.read(register).map_err(Error::Io)?;
        if value == u32::MAX { return Err(Error::Unavailable(register)); }
        Ok(value)
    }

    fn wait(&mut self, register: u32, mask: u32, expected: u32) -> Result<u32, Error<B::Fault>> {
        self.wait_for(register, mask, expected, 1_000_000)
    }

    fn wait_for(&mut self, register: u32, mask: u32, expected: u32, timeout: u64) -> Result<u32, Error<B::Fault>> {
        poll_register(self.bus, register, mask, expected, timeout)
    }

    fn update(&mut self, register: u32, clear: u32, set: u32) -> Result<(), Error<B::Fault>> {
        let value = self.mmio(register)?;
        self.bus.write(register, (value & !clear) | set).map_err(Error::Io)
    }

    fn power_state(&mut self, state: u32) -> Result<(), Error<B::Fault>> {
        self.update(0x64108, 0x00ff0000, (state << 20) | (state << 16))?;
        for lane in 0..2 { self.wait(0x64140 + lane * 4, PENDING, 0)?; }
        self.update(0x64108, 0x03000000, 0x03000000)?;
        self.wait(0x64108, 0x03000000, 0)?;
        Ok(())
    }

    /// Initialize the qualified non-reversed HDMI B lanes, with PLL and DDI
    /// still disabled. On failure retain PCI/power ownership for recovery.
    pub fn ready(&mut self) -> Result<(), Error<B::Fault>> {
        // Modesetting initializes CDCLK before PHY lanes. Do not begin a lane
        // reset on the post-FLR core-clock bypass state.
        if self.mmio(0x46070)? & 0xc0000000 != 0xc0000000 {
            return Err(Error::CoreClock);
        }
        if self.mmio(0x64100)? & (1 << 31) != 0 || self.mmio(0x641e0)? & 0xff000000 != 0 {
            return Err(Error::Active);
        }
        self.update(0x64104, 1 << 16, 0)?; // no lane reversal
        self.update(0x641e0, 0xf503, 0x8400)?; // MAXPCLK, forward clock, no SSC
        self.wait(0x64104, 1 << 24, 1 << 24)?;
        self.update(0x64108, 0xc0000000, 0xc0000000)?;
        self.wait(0x64108, 0x30000000, 0x30000000)?;
        self.update(0x641e0, 0x22000000, 0x20000000)?;
        match self.wait(0x641e0, 0x11000000, 0x10000000) {
            Ok(_) => {},
            Err(error @ Error::Timeout { .. }) => {
                // Both lanes are still in reset. The initial ownership check
                // established that no refclk request belonged to another owner.
                self.update(0x641e0, 0x22000000, 0)?;
                self.wait(0x641e0, 0x11000000, 0)?;
                self.update(0x64108, 0xc0000000, 0)?;
                self.wait_for(0x64108, 0x30000000, 0, 15_000_000)?;
                return Err(error);
            }
            Err(error) => return Err(error),
        }
        self.power_state(2)?;
        self.update(0x64108, 0xf0, 0x20)?;
        self.update(0x6410c, 0xff0f, 0)?;
        self.update(0x64108, 0xc0000000, 0)?;
        self.wait_for(0x64108, 0x30000000, 0, 15_000_000)?;
        self.power_state(2)
    }

    /// Request the master PLL only after configuring all four HDMI transmitters.
    pub fn start_hdmi_clock(&mut self, image: &super::intel_display_timing::HdmiPll)
        -> Result<u32, Error<B::Fault>> {
        let clock = self.mmio(0x641e0)?;
        if clock & 0xff000000 != 0x30000000 || self.mmio(0x64100)? & (1 << 31) != 0 {
            return Err(Error::Active);
        }
        for lane in 0..2 {
            for address in [0x402, 0x602] {
                let old = self.read(lane, address)?;
                self.write(lane, address, old & !0x40, true)?;
            }
            let control = self.read(lane, 0xc70)?;
            self.write(lane, 0xc70, control | 1, true)?;
        }
        self.bus.write(0x64130, image.clock_khz).map_err(Error::Io)?;
        self.state.requested_pll = true;
        self.update(0x641e0, 0x88000000, 0x80000000)?;
        self.wait_for(0x641e0, 0x44000000, 0x40000000, 3_200_000)
    }

    pub fn route_transcoder_a_clock(&mut self) -> Result<(), Error<B::Fault>> {
        if !self.state.requested_pll || self.mmio(0x46140)? != 0 || self.mmio(0x70008)? & 0xc0000000 != 0 {
            return Err(Error::Active);
        }
        self.state.transcoder_clock = true;
        self.bus.write(0x46140, 2 << 28).map_err(Error::Io)?;
        self.wait(0x46140, 0xf0000000, 2 << 28)?;
        Ok(())
    }

    pub fn start_transcoder(&mut self, timings: super::intel_display_timing::Timings)
        -> Result<u32, Error<B::Fault>> {
        if !self.state.transcoder_clock || self.mmio(0x70008)? & 0xc0000000 != 0
            || self.mmio(0x60400)? & (1 << 31) != 0 {
            return Err(Error::Active);
        }
        self.bus.write(0x70030, 0).map_err(Error::Io)?; // progressive 8 bpc RGB
        configure_pipe_chicken(self.bus, super::intel_display_timing::Pipe::A)?;
        write_pipe_misc2_bubble(self.bus, super::intel_display_timing::Pipe::A, false)?;
        self.update(0x604e0, 1 << 4, 1 << 15)?; // display version 14
        self.state.transcoder_running = true;
        self.bus.write(0x60400, timings.hdmi_b_function()).map_err(Error::Io)?;
        self.update(0x70008, 0, 1 << 31)?;
        self.wait_for(0x70008, 0xc0000000, 0xc0000000, 50_000_000)
    }

    pub fn enable_d2d(&mut self) -> Result<u32, Error<B::Fault>> {
        if !self.state.requested_pll || self.mmio(0x641e0)? & 0xc0000000 != 0xc0000000
            || self.mmio(0x64104)? & 0x30000000 != 0 {
            return Err(Error::Active);
        }
        self.state.requested_d2d = true;
        self.update(0x64104, 0, 1 << 29)?;
        self.wait(0x64104, 1 << 28, 1 << 28)
    }

    fn update_byte(&mut self, lane: u8, address: u16, mask: u8, bits: u8, commit: bool)
        -> Result<(), Error<B::Fault>> {
        let old = self.read(lane, address)?;
        self.write(lane, address, (old & !mask) | bits, commit)
    }

    /// Display version 14 C10 HDMI default preset 9 (swing 62, no
    /// pre/post cursor). Each PHY lane owns two transmitters.
    pub fn set_hdmi_signal_levels(&mut self) -> Result<(), Error<B::Fault>> {
        if !self.state.requested_d2d || self.mmio(0x64104)? & 0x30000000 != 0x30000000 {
            return Err(Error::Active);
        }
        for lane in 0..2 {
            self.update_byte(lane, 0xc70, 0, 4, true)?;
            self.update_byte(lane, 0xc23, 0xe0, 5 << 5, false)?;
            self.update_byte(lane, 0xc31, 0xe0, 6 << 5, true)?;
            for tx in 0..2 {
                let base = 0xd80 + u16::from(lane ^ tx) * 16;
                for (offset, level) in [(0, 0), (1, 62), (2, 0)] {
                    self.update_byte(lane, base + offset, 63, level, true)?;
                }
            }
            self.update_byte(lane, 0xd71, 0, 5, true)?;
            self.update_byte(lane, 0xc70, 0, 1, true)?;
            for base in [0xd80, 0xd90] {
                for (offset, expected) in [(0, 0), (1, 62), (2, 0)] {
                    let address = base + offset;
                    let observed = self.read(lane, address)? & 63;
                    if observed != expected { return Err(Error::Readback {address, expected, observed}); }
                }
            }
        }
        Ok(())
    }

    /// Enable four non-reversed TMDS lanes after programming their signal levels.
    pub fn enable_hdmi_port(&mut self) -> Result<u32, Error<B::Fault>> {
        if !self.state.requested_d2d || self.mmio(0x64104)? & 0x30000080 != 0x30000080
            || self.mmio(0x64100)? & (1 << 31) != 0 {
            return Err(Error::Active);
        }
        self.update(0x64104, (1 << 16) | 14, 6)?;
        self.state.requested_port = true;
        self.bus.write(0x64100, (1 << 31) | 6).map_err(Error::Io)?;
        self.mmio(0x64100)?;
        self.wait_for(0x64104, 1 << 7, 0, 10_000_000)
    }

    fn next_frame(&mut self) -> Result<u32, Error<B::Fault>> {
        let frame = self.mmio(0x70040)?;
        self.wait_for(0x70040, 1, (frame ^ 1) & 1, 75_000_000)
    }

    /// Compare the primary plane tap and the pipe output after color processing.
    fn sample_crc(&mut self) -> Result<[[u32; 3]; 2], Error<B::Fault>> {
        const DONE: u32 = 1 << 28;
        const EVENTS: u32 = DONE | (1 << 31) | (1 << 18);
        let mask = self.mmio(0x44404)?;
        let enables = self.mmio(0x4440c)?;
        // Collect identity bits by polling. Keep delivery to the CPU disabled
        // for the events we temporarily unmask.
        self.update(0x4440c, EVENTS, 0)?;
        let sampled = (|| {
            self.update(0x44404, EVENTS, 0)?;
            let mut samples = [[0;3]; 2];
            for (sample, control) in samples.iter_mut().zip([0x80000000, 0xc0000000]) {
                self.bus.write(0x60050, control).map_err(Error::Io)?;
                sample[0] = self.mmio(0x60050)?;
                for _ in 0..4 { self.next_frame()?; }
                self.bus.write(0x44408, DONE).map_err(Error::Io)?;
                for _ in 0..2 { self.next_frame()?; }
                sample[1] = self.mmio(0x44408)?;
                sample[2] = self.bus.read(0x60064).map_err(Error::Io)?;
            }
            Ok(samples)
        })();
        self.bus.write(0x44404, mask).map_err(Error::Io)?;
        self.bus.write(0x44408, DONE).map_err(Error::Io)?;
        self.bus.write(0x4440c, enables).map_err(Error::Io)?;
        sampled
    }

    pub fn arm_primary(&mut self, timings: super::intel_display_timing::Timings)
        -> Result<u32, Error<B::Fault>> {
        use super::intel_display_timing::SCANOUT_GGTT;
        if !self.state.requested_port || !self.state.transcoder_running || !timings.fits_scanout()
            || self.mmio(0x70180)? >> 31 != 0 || self.mmio(0x7019c)? != SCANOUT_GGTT {
            return Err(Error::Active);
        }
        let (size, _) = timings.linear_plane(super::intel_display_timing::SCANOUT_BYTES)
            .ok_or(Error::Address)?;
        self.state.width = (size & 0xffff) + 1;
        self.state.height = (size >> 16) + 1;
        self.state.src_width = self.state.width;
        self.state.src_height = self.state.height;
        self.state.rgbx = false;
        self.state.scaler_active = false;
        self.state.normal_ddb = self.mmio(0x7027c)? & 0x0fff0fff;
        self.state.minimal_ddb = false;
        self.state.primary_armed = true;
        self.state.layout = PlaneLayout::Linear;
        self.state.pitch = super::intel_display_timing::SCANOUT_PITCH as u32;
        self.bus.write(0x70180, 0x84000000).map_err(Error::Io)?; // linear XRGB8888
        self.bus.write(0x7019c, SCANOUT_GGTT).map_err(Error::Io)?;
        self.wait_for(0x701ac, 0xfffff000, SCANOUT_GGTT, 75_000_000)?;
        self.next_frame()
    }

    #[cfg_attr(not(test),allow(dead_code))]
    pub fn present_primary(&mut self, timings: super::intel_display_timing::Timings)
        -> Result<(u32,u32,[[[u32;3];2];3]), Error<B::Fault>> {
        self.present_primary_with_pins(timings,|_|Some(()),|_,_|true)
    }

    pub(crate) fn present_primary_with_pins<T>(&mut self, timings: super::intel_display_timing::Timings,
        pin:impl Fn(u32)->Option<T>, ack:impl Fn(T,u32)->bool)
        -> Result<(u32,u32,[[[u32;3];2];3]), Error<B::Fault>> {
        use super::intel_display_timing::SCANOUT_GGTT;
        let flip=pin(SCANOUT_GGTT).ok_or(Error::Active)?;
        let first = self.arm_primary(timings)?;
        if !ack(flip,SCANOUT_GGTT){return Err(Error::Active);}
        let mut crc = [[[0;3];2];3];
        crc[0] = self.sample_crc()?;
        for (address, sample) in [super::intel_display_timing::SECOND_SCANOUT_GGTT, SCANOUT_GGTT].into_iter().zip(&mut crc[1..]) {
            for _ in 0..360 { self.next_frame()?; }
            let flip=pin(address).ok_or(Error::Active)?;
            self.bus.write(0x7019c, address).map_err(Error::Io)?;
            self.wait_for(0x701ac, 0xfffff000, address, 75_000_000)?;
            self.next_frame()?;
            if !ack(flip,address){return Err(Error::Active);}
            *sample = self.sample_crc()?;
        }
        let last = self.next_frame()?;
        Ok((first,last,crc))
    }

    pub fn flip_primary(&mut self, address: u32, immediate: bool) -> Result<(), Error<B::Fault>> {
        self.flip_surface(address, PlaneLayout::Linear, super::intel_display_timing::SCANOUT_PITCH as u32, immediate)
    }

    pub fn flip_surface(&mut self, address:u32, layout:PlaneLayout, pitch:u32, immediate:bool) -> Result<(), Error<B::Fault>> {
        self.arm_surface(address,layout,pitch,immediate)?;
        self.wait_for(0x701ac,0xfffff000,address,75_000_000)?;
        self.state.layout = layout;
        self.state.pitch = pitch;
        Ok(())
    }

    pub fn arm_surface(&mut self,address:u32,layout:PlaneLayout,pitch:u32,immediate:bool)->Result<(),Error<B::Fault>> {
        self.arm_surface_damage(address, layout, pitch, immediate, &aluminos_scene::DamageRegion::Full)
    }

    pub fn arm_surface_damage(&mut self,address:u32,layout:PlaneLayout,pitch:u32,immediate:bool,
        _damage:&aluminos_scene::DamageRegion)->Result<(),Error<B::Fault>> {
        let surface = PlaneSurface { width: self.state.width, height: self.state.height, rgbx: false };
        self.arm_surface_scaled(address, layout, pitch, surface, immediate)
    }

    pub fn arm_surface_scaled(&mut self, address: u32, layout: PlaneLayout, pitch: u32,
        surface: PlaneSurface, immediate: bool) -> Result<(), Error<B::Fault>> {
        if !self.state.primary_armed { return Err(Error::Active); }
        if address == 0 || address & 4095 != 0 { return Err(Error::Address); }
        let min_pitch = surface.width.checked_mul(4).ok_or(Error::Address)?;
        if pitch < min_pitch { return Err(Error::Address); }
        let plan = aspect_fit(surface.width, surface.height, self.state.width, self.state.height)
            .ok_or(Error::Address)?;
        let scaled = match plan {
            ScalerPlan::Native => None,
            ScalerPlan::Scaled(rect) => Some(rect),
        };
        // Display 14 forbids async page flips while a plane scaler is bound.
        let immediate = immediate && scaled.is_none();
        let geometry_change = self.state.src_width != surface.width
            || self.state.src_height != surface.height
            || self.state.scaler_active != scaled.is_some();
        let layout_change = self.state.layout != layout
            || self.state.pitch != pitch
            || self.state.rgbx != surface.rgbx
            || geometry_change;
        // Stride, tiling, color order and scaler changes must latch at vblank together with SURF.
        let allocation_change = self.state.minimal_ddb != immediate;
        let (control,stride) = layout
            .registers_with_order(pitch, immediate && !layout_change && !allocation_change, surface.rgbx)
            .ok_or(Error::Address)?;
        if layout_change || allocation_change {
            let (watermark, minimum) = layout.async_watermark(self.state.width);
            self.bus.write(0x70240,watermark).map_err(Error::Io)?;
            self.bus.write(0x7027c,if immediate { minimum } else { self.state.normal_ddb }).map_err(Error::Io)?;
        }
        if layout_change {
            self.bus.write(0x70188,stride).map_err(Error::Io)?;
        }
        if geometry_change {
            let size = ((surface.height - 1) << 16) | (surface.width - 1);
            self.bus.write(0x7018c, 0).map_err(Error::Io)?;
            self.bus.write(0x70190, size).map_err(Error::Io)?;
            if scaled.is_some() || self.state.scaler_active {
                write_plane_scaler(
                    self.bus,
                    super::intel_display_timing::Pipe::A,
                    scaled.map(|_| (surface.width, surface.height)),
                    scaled,
                )?;
            }
        }
        self.bus.write(0x70180,control).map_err(Error::Io)?;
        self.bus.write(0x7019c,address).map_err(Error::Io)?;
        self.state.minimal_ddb = immediate;
        self.state.src_width = surface.width;
        self.state.src_height = surface.height;
        self.state.rgbx = surface.rgbx;
        self.state.scaler_active = scaled.is_some();
        Ok(())
    }

    pub fn poll_surface(&mut self,address:u32,layout:PlaneLayout,pitch:u32)->Result<bool,Error<B::Fault>> {
        if self.mmio(0x701ac)? & 0xfffff000 != address{return Ok(false);}
        self.state.layout=layout;
        self.state.pitch=pitch;
        Ok(true)
    }

    /// Retire a ready PHY with no running PLL or transmitter before releasing
    /// its display well. Do not silently turn off a live producer.
    pub fn disable(&mut self) -> Result<(), Error<B::Fault>> {
        if self.state.primary_armed {
            if self.state.scaler_active {
                write_plane_scaler(self.bus, super::intel_display_timing::Pipe::A, None, None)?;
                self.state.scaler_active = false;
            }
            self.bus.write(0x60050, 0).map_err(Error::Io)?;
            self.bus.write(0x70180, 0).map_err(Error::Io)?;
            self.bus.write(0x7019c, 0).map_err(Error::Io)?;
            self.next_frame()?;
            self.next_frame()?;
            self.state.primary_armed = false;
        }
        if self.state.transcoder_running {
            self.update(0x70008, 1 << 31, 0)?;
            self.wait_for(0x70008, 0xc0000000, 0, 50_000_000)?;
            self.bus.write(0x60400, 0).map_err(Error::Io)?;
            self.state.transcoder_running = false;
        }
        if self.state.requested_port {
            self.update(0x64100, 1 << 31, 0)?;
            self.wait_for(0x64104, 1 << 7, 1 << 7, 10_000_000)?;
            self.state.requested_port = false;
        }
        if self.mmio(0x64100)? & (1 << 31) != 0 || (!self.state.requested_pll && self.mmio(0x641e0)? & 0xcc000000 != 0) {
            return Err(Error::Active);
        }
        if self.state.requested_d2d {
            self.update(0x64104, 1 << 29, 0)?;
            self.wait(0x64104, 1 << 28, 0)?;
            self.state.requested_d2d = false;
        } else if self.mmio(0x64104)? & 0x30000000 != 0 {
            return Err(Error::Active);
        }
        if self.state.transcoder_clock {
            if self.mmio(0x70008)? & 0xc0000000 != 0 { return Err(Error::Active); }
            self.bus.write(0x46140, 0).map_err(Error::Io)?;
            self.wait(0x46140, 0xf0000000, 0)?;
            self.state.transcoder_clock = false;
        }
        self.power_state(9)?;
        self.update(0x641e0, 0xaa000000, 0)?;
        if self.state.requested_pll {
            self.bus.write(0x64130, 0).map_err(Error::Io)?;
        }
        self.wait(0x641e0, 0x55000000, 0)?;
        self.state.requested_pll = false;
        self.update(0x641e0, 0xf400, 0)
    }

    pub fn read(&mut self, lane:u8, address:u16) -> Result<u8,Error<B::Fault>> {
        MessageBus::new(self.bus,0x64140).read(lane,address)
    }

    pub fn write(&mut self, lane:u8, address:u16, data:u8, committed:bool) -> Result<(),Error<B::Fault>> {
        MessageBus::new(self.bus,0x64140).write(lane,address,data,committed)
    }

    /// Configure the master lane while the transmitter and port PLL are idle.
    pub fn program_hdmi(&mut self, image: &super::intel_display_timing::HdmiPll)
        -> Result<(), Error<B::Fault>> {
        for lane in 0..2 {
            let control = self.read(lane, 0xc70)?;
            self.write(lane, 0xc70, control | 4, true)?;
        }
        for (index, byte) in image.pll.iter().enumerate() {
            self.write(0, 0xc00 + index as u16, *byte, index % 4 == 0)?;
        }
        self.write(0, 0xc20, image.cmn, true)?;
        self.write(0, 0xc30, image.tx, true)?;
        for lane in 0..2 {
            let width = self.read(lane, 0xd02)?;
            self.write(lane, 0xd02, width & !3, true)?;
        }
        let control = self.read(0, 0xc70)?;
        self.write(0, 0xc70, control | 3, true)
    }

    /// Twenty PLL bytes followed by CMN0 and TX0, with the original register
    /// access control restored before a successful snapshot can escape.
    pub fn snapshot(&mut self) -> Result<[u8; 22], Error<B::Fault>> {
        let control = self.read(0, 0xc70)?;
        let result = (|| {
            self.write(0, 0xc70, control | 4, true)?;
            let mut values = [0; 22];
            for (index, value) in values[..20].iter_mut().enumerate() {
                *value = self.read(0, 0xc00 + index as u16)?;
            }
            values[20] = self.read(0, 0xc20)?;
            values[21] = self.read(0, 0xc30)?;
            Ok(values)
        })();
        self.write(0, 0xc70, control, true)?;
        result
    }
}

/// CX0 sideband registers share a transaction protocol on C10 and C20.
pub(crate) struct MessageBus<'a,B> { bus:&'a mut B, control:u32, reset_after:bool }
impl<'a,B:Bus> MessageBus<'a,B> {
    pub(crate) fn new(bus:&'a mut B, control:u32) -> Self { Self { bus, control, reset_after: true } }
    pub(crate) fn new_for(bus:&'a mut B, control:u32, display30:bool) -> Self {
        Self { bus, control, reset_after: !display30 }
    }
    fn mmio(&mut self, reg:u32) -> Result<u32,Error<B::Fault>> {
        let value=self.bus.read(reg).map_err(Error::Io)?;
        if value==u32::MAX { return Err(Error::Unavailable(reg)); }
        Ok(value)
    }
    fn wait(&mut self, register:u32, mask:u32, expected:u32) -> Result<u32,Error<B::Fault>> {
        poll_register(self.bus, register, mask, expected, 1_000_000)
    }
    fn clear(&mut self, lane: u8) -> Result<(), Error<B::Fault>> {
        let register = self.control + 8 + u32::from(lane) * 4;
        let value = self.mmio(register)?;
        self.bus.write(register, value | READY | ERROR).map_err(Error::Io)
    }

    fn reset(&mut self, lane: u8) -> Result<(), Error<B::Fault>> {
        let register = self.control + u32::from(lane) * 4;
        self.bus.write(register, RESET).map_err(Error::Io)?;
        self.wait(register, RESET, 0)?;
        self.clear(lane)
    }

    fn transaction(&mut self, lane: u8, address: u16, data: Option<(u8, bool)>)
        -> Result<u8, Error<B::Fault>> {
        if lane > 1 || address > 0xfff { return Err(Error::Address); }
        let control = self.control + u32::from(lane) * 4;
        let status = control + 8;
        let result = (|| {
            self.wait(control, PENDING, 0)?;
            // Never accept a ready response left by a previous transaction.
            self.clear(lane)?;
            let command = match data { None => 3, Some((_, true)) => 2, Some((_, false)) => 1 };
            self.bus.write(control, PENDING | (command << 27)
                | (u32::from(data.map_or(0, |(value, _)| value)) << 16)
                | u32::from(address)).map_err(Error::Io)?;
            let response = if let Some((_, committed)) = data {
                self.wait(control, PENDING, 0)?;
                if committed { self.wait(status, READY, READY)? } else { self.mmio(status)? }
            } else { self.wait(status, READY, READY)? };
            if response & ERROR != 0 { return Err(Error::Response(response)); }
            if !matches!(data, Some((_, false))) {
                let expected = if data.is_some() { 5 } else { 4 };
                if (response >> 27) & 0xf != expected { return Err(Error::Response(response)); }
            }
            Ok((response >> 16) as u8)
        })();
        // MTL/LNL (Display < 30) require the message-bus settling workaround
        // after success; Display 30+ only needs reset on transaction error.
        if self.reset_after || result.is_err() {
            self.reset(lane)?;
        }
        result
    }

    pub fn read(&mut self, lane: u8, address: u16) -> Result<u8, Error<B::Fault>> {
        self.transaction(lane, address, None)
    }

    pub fn write(&mut self, lane: u8, address: u16, value: u8, committed: bool)
        -> Result<(), Error<B::Fault>> {
        self.transaction(lane, address, Some((value, committed))).map(|_| ())
    }

    pub fn update_byte(&mut self, lane: u8, address: u16, mask: u8, bits: u8, committed: bool)
        -> Result<(), Error<B::Fault>> {
        let old = self.read(lane, address)?;
        self.write(lane, address, (old & !mask) | bits, committed)
    }
}

/// Program a C10 PHY for four-lane 8b/10b DisplayPort (eDP/DP) using Intel's
/// MIT-licensed `mtl_c10_dp_{rbr,hbr1,hbr2,hbr3}` PLL images and enable all
/// four lane transmitters.
pub(crate) fn program_four_lane_c10_dp<B: Bus>(
    bus: &mut MessageBus<'_, B>,
    rate: u8,
) -> Result<(), Error<B::Fault>> {
    // From Linux intel_cx0_phy.c (MIT, Copyright Intel Corporation):
    // tx=0x10, cmn=0x21 for all four standard DP 1.4 link rates.
    // Non-SSC mode clears pll[4..=8] (C10_PLL_SSC_REG_START_IDX..+5) per
    // intel_c10pll_update_pll() to match PORT_CLOCK_CTL SSC=0.
    let pll: [u8; 20] = match rate {
        0x06 => [0xb4, 0, 0x30, 0x1, 0, 0, 0, 0, 0, 1, 0, 0, 0xc0, 0, 0, 2, 0x84, 0x4f, 0xe5, 0x23],
        0x0a => [0xf4, 0, 0xf8, 0x0, 0, 0, 0, 0, 0, 1, 0, 0, 0xa0, 0, 0, 1, 0x84, 0x4f, 0xe5, 0x23],
        0x14 => [0xf4, 0, 0xf8, 0x0, 0, 0, 0, 0, 0, 1, 0, 0, 0xa0, 0, 0, 0, 0x84, 0x4f, 0xe5, 0x23],
        0x1e => [0x34, 0, 0x84, 0x1, 0, 0, 0, 0, 0, 1, 0, 0, 0xf0, 0, 0, 0, 0x84, 0x0f, 0xe5, 0x23],
        _ => return Err(Error::Address),
    };
    for lane in 0..2 {
        bus.update_byte(lane, 0xc70, 0, 4, true)?;
    }
    for (index, byte) in pll.iter().enumerate() {
        bus.write(0, 0xc00 + index as u16, *byte, index % 4 == 0)?;
    }
    bus.write(0, 0xc20, 0x21, true)?;
    bus.write(0, 0xc30, 0x10, true)?;
    for lane in 0..2 {
        bus.update_byte(lane, 0xd02, 3, 0, true)?;
    }
    // Commit PLL configuration on master lane 0 (MASTER_LANE | UPDATE_CFG).
    bus.update_byte(0, 0xc70, 0, 3, true)?;
    // Enable all four transmitters (clear CONTROL2_DISABLE_SINGLE_TX = 0x40).
    for lane in 0..2 {
        bus.update_byte(lane, 0xc70, 0, 4, true)?;
        for tx in [0x402, 0x602] {
            bus.update_byte(lane, tx, 0x40, 0, true)?;
        }
        bus.update_byte(lane, 0xc70, 0, 1, true)?;
    }
    Ok(())
}

/// Apply Intel's `_mtl_c10_trans_dp14` eDP voltage swing and pre-emphasis levels
/// (`C10_CMN3_TXVBOOST=4`, `C10_TX1_TERMCTL=2`) to all four lanes of a C10 PHY.
pub(crate) fn set_four_lane_c10_edp_levels<B: Bus>(
    bus: &mut MessageBus<'_, B>,
    swing: u8,
    emphasis: u8,
) -> Result<(), Error<B::Fault>> {
    let (vswing, post_cursor) = match (swing, emphasis) {
        (0, 0) => (26, 0),
        (0, 1) => (33, 6),
        (0, 2) => (38, 11),
        (0, 3) => (43, 19),
        (1, 0) => (39, 0),
        (1, 1) => (45, 7),
        (1, 2) => (46, 13),
        (2, 0) => (46, 0),
        (2, 1) => (55, 7),
        (3, 0) => (62, 0),
        _ => return Err(Error::Address),
    };
    for lane in 0..2 {
        bus.update_byte(lane, 0xc70, 0, 4, true)?;
        bus.update_byte(lane, 0xc23, 0xe0, 4 << 5, false)?;
        bus.update_byte(lane, 0xc31, 0xe0, 2 << 5, true)?;
        for tx in 0..2 {
            let base = 0xd80 + u16::from(lane ^ tx) * 16;
            for (offset, level) in [(0, 0u8), (1, vswing), (2, post_cursor)] {
                bus.update_byte(lane, base + offset, 63, level, true)?;
            }
        }
        bus.update_byte(lane, 0xd71, 0, 5, true)?;
        bus.update_byte(lane, 0xc70, 0, 1, true)?;
    }
    Ok(())
}

/// Enable MAC LFPS transmission in C10 PHY Common Control 0 (`PHY_CMN1_CONTROL(tx, 0)`,
/// bit 1 = `CONTROL0_MAC_TRANSMIT_LFPS`) on all four eDP transmitters. Required by
/// Xe2LPD/Xe3LPD BSpec step 6.k so AUX-less ALPM can wake the eDP sink from SLEEP.
pub(crate) fn enable_c10_mac_transmit_lfps<B: Bus>(
    bus: &mut MessageBus<'_, B>,
) -> Result<(), Error<B::Fault>> {
    for lane in 0..2 {
        bus.update_byte(lane, 0xc70, 0, 4, true)?;
        for reg in [0x800u16, 0xa00u16] {
            bus.update_byte(lane, reg, 0x02, 0x02, true)?;
        }
        bus.update_byte(lane, 0xc70, 0, 1, true)?;
    }
    Ok(())
}

pub(crate) fn poll_register<B: Bus>(bus: &mut B, register: u32, mask: u32, expected: u32, timeout: u64) -> Result<u32, Error<B::Fault>> {
    let start = bus.now_ns();
    let mut previous = start;
    let mut observed = 0;
    for _ in 0..100_000 {
        let now = bus.now_ns();
        if now < previous { return Err(Error::Clock); }
        previous = now;
        observed = bus.read(register).map_err(Error::Io)?;
        if observed == u32::MAX { return Err(Error::Unavailable(register)); }
        if observed & mask == expected { return Ok(observed); }
        if now - start >= timeout { break; }
        bus.relax();
    }
    Err(Error::Timeout { register, mask, expected, observed })
}
