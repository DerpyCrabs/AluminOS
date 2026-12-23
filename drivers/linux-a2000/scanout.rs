// SPDX-License-Identifier: GPL-2.0
//! GA106 C67E primary plane and page flips. The wire contract follows AluminOS
//! nvidia_gpu_ctrl/{methods,display}.derp and nvidia_probe.rs. Each surface has
//! a per-window context DMA covering the pinned VRAM range from offset zero.
//! The caller owns C67D routing, link training, core UPDATE and producer fences.
#![forbid(unsafe_code)]

use core::mem::{self, ManuallyDrop};

/// Validation, transport and presentation failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Bad geometry, method argument, or ring cursor.
    Invalid,
    /// Wait for a page flip or free ring space.
    Busy,
    /// The transport could not access a DMA buffer or register.
    Io,
    /// The hardware reported a fault or the window needs recovery.
    Fault,
    /// Display progress or timestamp publication stalled.
    Timeout,
}

/// Uncompressed, single-sample 32-bpp scanout pixel format (C67E SET_PARAMS_FORMAT).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// 8-bit per channel XRGB8888 / ARGB8888 (`NVC67E_SET_PARAMS_FORMAT_A8R8G8B8 = 0xCF`).
    Xrgb8888,
    /// 10-bit per channel XRGB2101010 / ARGB2101010 (`NVC67E_SET_PARAMS_FORMAT_A2R10G10B10 = 0xDF`).
    Xrgb2101010,
    /// 10-bit per channel XBGR2101010 / ABGR2101010 (`NVC67E_SET_PARAMS_FORMAT_A2B10G10R10 = 0xD1`).
    Xbgr2101010,
}

impl Format {
    /// Decode compact kernel-internal format code (0=XR24, 1=XR30, 2=XB30).
    pub const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Xrgb2101010,
            2 => Self::Xbgr2101010,
            _ => Self::Xrgb8888,
        }
    }

    /// Hardware C67E SET_PARAMS_FORMAT value.
    pub const fn hw_code(self) -> u32 {
        match self {
            Self::Xrgb8888 => 0xcf,
            Self::Xrgb2101010 => 0xdf,
            Self::Xbgr2101010 => 0xd1,
        }
    }
}

/// Uncompressed, single-sample 32-bpp layout. The DMA object selects pitch vs tiled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// Pitched rows with a stride divisible by 64 bytes.
    Linear,
    /// Log2 of the number of 8-row GOBs in a vertical block.
    BlockLinear(u8),
}

/// Checked plane geometry. The memory manager must also verify the BO kind,
/// modifier and pin against the actual context DMA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Surface {
    size: u32,
    pitch: u32,
    block: u32,
    format: Format,
}

impl Surface {
    /// Validate the complete padded allocation, including the final GOB row.
    pub fn new(
        width: u32,
        height: u32,
        pitch: u32,
        layout: Layout,
        bytes: u64,
    ) -> Result<Self, Error> {
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || pitch < width * 4
            || pitch & 63 != 0
            || pitch >> 6 >= 8192
        {
            return Err(Error::Invalid);
        }
        let (block, rows, align) = match layout {
            Layout::Linear => (0, 1u64, 4096u64),
            Layout::BlockLinear(log @ 0..=5) => {
                (u32::from(log), 8u64 << log, (512u64 << log).max(4096))
            }
            _ => return Err(Error::Invalid),
        };
        let padded = u64::from(height).next_multiple_of(rows);
        if bytes % align != 0 || bytes < padded * u64::from(pitch) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            size: width | (height << 16),
            pitch: pitch / 64,
            block,
            format: Format::Xrgb8888,
        })
    }

    /// Override the 32-bpp pixel format (e.g. 10-bit `XR30` / `XB30`).
    pub const fn with_format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    fn image(self, context: u32, control: u32) -> [u32; 14] {
        [
            method(0x224),
            self.size,
            method(0x228),
            self.block,
            method(0x230),
            self.pitch,
            method(0x22c),
            self.format.hw_code(),
            method(0x240),
            context,
            method(0x260),
            0,
            method(0x308),
            control,
        ]
    }
}

const fn method(address: u32) -> u32 {
    (1 << 18) | address
}

/// A window with a valid notifier DMA handle. The notifier page must be
/// coherent and shared only with windows using disjoint 16-byte slots.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
    index: u32,
    notifier: u32,
}

/// Presentation control for an already active window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Change on the next vertical blank.
    Fifo,
    /// Allow a tearing update.
    Immediate,
}

impl Plane {
    /// Use the hardware window index assigned by the display controller.
    pub fn new(index: u32, notifier: u32) -> Result<Self, Error> {
        if index >= 32 || notifier == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self { index, notifier })
    }

    fn update(self, slot: u32, core: bool, windows: u32) -> [u32; 10] {
        [
            method(0x21c),
            self.notifier,
            method(0x220),
            slot,
            method(0x370),
            u32::from(core),
            method(0x374),
            windows,
            method(0x200),
            1,
        ]
    }

    /// Build the window side of a modeset, including the interlocked UPDATE.
    /// Pass `Some(ilut_handle)` for FP16 composition mode (required for hardware
    /// cursor blending); pass `None` for composition-bypass self-test mode.
    pub fn primary(
        self,
        surface: Surface,
        context: u32,
        ilut: Option<u32>,
        slot: u32,
        windows: u32,
    ) -> Result<[u32; 87], Error> {
        if windows & (1 << self.index) == 0
            || context == 0
            || matches!(ilut, Some(0))
            || slot > 4080
            || slot & 15 != 0
        {
            return Err(Error::Invalid);
        }
        let mut words = [0; 87];
        words[0] = 0x60000001;
        words[1..15].copy_from_slice(&surface.image(context, 0));
        for (pair, addr) in words[15..53].chunks_exact_mut(2).zip([
            0x290, 0x294, 0x298, 0x2a4, 0x2a8, 0x2ec, 0x2f0, 0x2f4, 0x33c, 0x440, 0x444, 0x448,
            0x528, 0x45c, 0x4a0, 0x4bc, 0x53c, 0x580, 0x59c,
        ]) {
            pair[0] = method(addr);
            pair[1] = match addr {
                0x298 | 0x2a4 => surface.size,
                0x2a8 => 17,
                0x2ec => if ilut.is_some() { 0xff0 } else { 1 << 16 },
                0x2f0 => if ilut.is_some() { 0xff } else { 0 },
                0x2f4 => if ilut.is_some() { 0x11 } else { 0 },
                0x440 => if ilut.is_some() { (1029 << 8) | (2 << 2) } else { 0 },
                0x444 => ilut.unwrap_or(0),
                _ => 0,
            };
        }
        for (i, pair) in words[53..77].chunks_exact_mut(2).enumerate() {
            pair[0] = method(0x400 + 4 * i as u32);
            pair[1] = u32::from(i % 5 == 0) << 16;
        }
        words[77..].copy_from_slice(&self.update(slot, true, windows));
        Ok(words)
    }

    /// Detach all six surface contexts with a matching core interlock. Keep
    /// the old pins until the window and core have both completed the UPDATE.
    pub fn disable(self, slot: u32, windows: u32) -> Result<[u32; 23], Error> {
        if windows & (1 << self.index) == 0 || slot > 4080 || slot & 15 != 0 {
            return Err(Error::Invalid);
        }
        let mut words = [0; 23];
        words[0] = 0x60000001;
        for (i, pair) in words[1..13].chunks_exact_mut(2).enumerate() {
            pair[0] = method(0x240 + i as u32 * 4);
        }
        words[13..].copy_from_slice(&self.update(slot, true, windows));
        Ok(words)
    }

    /// Build a window-only UPDATE. No wait on other outputs or the core.
    pub fn flip(
        self,
        surface: Surface,
        context: u32,
        slot: u32,
        mode: Mode,
    ) -> Result<[u32; 25], Error> {
        if context == 0 || slot > 4080 || slot & 15 != 0 {
            return Err(Error::Invalid);
        }
        let control = match mode {
            Mode::Fifo => 1,
            Mode::Immediate => 16,
        };
        let mut words = [0; 25];
        words[0] = 0x60000001;
        words[1..15].copy_from_slice(&surface.image(context, control));
        words[15..].copy_from_slice(&self.update(slot, false, 1 << self.index));
        Ok(words)
    }
}

/// Initial contents for a 16-byte slot. Hardware never writes 1 as the low
/// limb, and the 61-bit nanosecond timer never writes all ones as the high.
pub const ARMED: [u32; 4] = [0, 0, 1, u32::MAX];

/// Access to one 4096-byte DMA ring, its control BAR, and a notifier page.
/// All offsets are bytes. Accesses must be ordered as issued. In particular
/// PUT requires a DMA write barrier and notifier reads must sample memory
/// afresh with DMA acquire ordering. Surface pins outlive access to the ring.
pub trait Dma {
    /// Read the hardware GET cursor.
    fn get(&mut self) -> Result<u32, Error>;
    /// Copy words to the reserved range without advancing PUT.
    fn write_ring(&mut self, offset: u32, words: &[u32]) -> Result<(), Error>;
    /// Publish pending writes and advance the hardware PUT cursor.
    fn put(&mut self, offset: u32) -> Result<(), Error>;
    /// Reset one unowned slot before publishing the flip.
    fn arm(&mut self, slot: u32, initial: [u32; 4]) -> Result<(), Error>;
    /// Read one aligned word from the coherent notifier page.
    fn read_notifier(&mut self, offset: u32) -> Result<u32, Error>;
}

fn reserve(put: u32, get: u32) -> Result<(u32, u32), Error> {
    const BYTES: u32 = 25 * 4;
    if put > 4092 || get > 4092 || (put | get) & 3 != 0 {
        return Err(Error::Invalid);
    }
    // Reserve the last dword for JUMP. Keep five dwords of clearance when
    // writing behind GET, including when a batch wraps to the ring head.
    let start = if put + BYTES > 4092 {
        if put < get {
            return Err(Error::Busy);
        }
        0
    } else {
        put
    };
    let end = start + BYTES;
    if (put < get || start != put) && end + 20 >= get {
        return Err(Error::Busy);
    }
    Ok((start, end))
}

/// A pinned scanout BO and its active context DMA reference. P owns both.
pub struct Frame<P> {
    surface: Surface,
    context: u32,
    pin: P,
}

impl<P> Frame<P> {
    /// Called after pinning and binding the BO for this window.
    pub fn new(surface: Surface, context: u32, pin: P) -> Result<Self, Error> {
        if context == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            surface,
            context,
            pin,
        })
    }
}

struct Pending<P> {
    frame: ManuallyDrop<Frame<P>>,
    mode: Mode,
    start_ns: u64,
    begun_ns: Option<u64>,
}

/// One in-flight flip at most. Preserve both pins on timeout or a possibly
/// posted MMIO write. Dropping a live window deliberately leaks those pins
/// to prevent scanout from freed memory. Use `after_stop` on teardown.
#[must_use]
pub struct Window<P> {
    plane: Plane,
    put: u32,
    slot: u32,
    current: ManuallyDrop<Frame<P>>,
    pending: Option<Pending<P>>,
    stamp: u64,
    faulted: bool,
}

impl<P> Window<P> {
    /// Adopt a completed modeset. The setup slot must be outside the flip
    /// range `1024..2048`. Pass the last observed hardware stamp and PUT.
    pub fn adopt(plane: Plane, current: Frame<P>, put: u32, stamp: u64) -> Self {
        Self {
            plane,
            put,
            slot: 1024 + plane.index * 32,
            current: ManuallyDrop::new(current),
            pending: None,
            stamp,
            faulted: false,
        }
    }

    /// Queue a producer-ready frame. Errors before posting leave the old
    /// surface active. An uncertain PUT requires a confirmed display stop.
    pub fn submit(
        &mut self,
        dma: &mut impl Dma,
        next: Frame<P>,
        mode: Mode,
        now_ns: u64,
    ) -> Result<(), Error> {
        if self.faulted {
            return Err(Error::Fault);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if next.surface.size != self.current.surface.size {
            return Err(Error::Invalid);
        }
        let words = self
            .plane
            .flip(next.surface, next.context, self.slot, mode)?;
        let (start, end) = reserve(self.put, dma.get()?)?;
        dma.arm(self.slot, ARMED)?;
        dma.write_ring(start, &words)?;
        let wrap = start != self.put;
        if wrap {
            dma.write_ring(self.put, &[0x20000000])?;
        }
        self.pending = Some(Pending {
            frame: ManuallyDrop::new(next),
            mode,
            start_ns: now_ns,
            begun_ns: None,
        });
        self.faulted = true;
        if wrap {
            dma.put(0)?;
        }
        dma.put(end)?;
        self.put = end;
        self.faulted = false;
        Ok(())
    }

    /// A single bounded observation. GET does not release a buffer. Only a
    /// fresh, stable timestamp after BEGUN or FINISHED retires the old BO.
    pub fn poll(&mut self, dma: &mut impl Dma, now_ns: u64) -> Result<Option<(u64, P)>, Error> {
        if self.faulted {
            return Err(Error::Fault);
        }
        let Some(pending) = self.pending.as_mut() else {
            return Ok(None);
        };
        self.faulted = true;
        if let Some(stamp) = pending.observe(dma, self.slot, now_ns, self.stamp)? {
            let Some(done) = self.pending.take() else {
                return Err(Error::Fault);
            };
            let old = mem::replace(&mut self.current, done.frame);
            self.stamp = stamp;
            self.slot ^= 16;
            self.faulted = false;
            return Ok(Some((stamp, ManuallyDrop::into_inner(old).pin)));
        }
        self.faulted = false;
        Ok(None)
    }

    /// Release any remaining pins after the caller has confirmed hardware
    /// disable or reset. A timeout alone is insufficient.
    pub fn after_stop(self) {
        let _ = self.take_after_stop();
    }

    /// Extract the remaining active and pending pins after confirmed hardware
    /// disable, so callers can unbind dynamic context DMA entries before drop.
    pub fn take_after_stop(self) -> (P, Option<P>) {
        let cur = ManuallyDrop::into_inner(self.current).pin;
        let pend = self.pending.map(|p| ManuallyDrop::into_inner(p.frame).pin);
        (cur, pend)
    }
}

impl<P> Pending<P> {
    fn observe(
        &mut self,
        dma: &mut impl Dma,
        slot: u32,
        now: u64,
        previous: u64,
    ) -> Result<Option<u64>, Error> {
        if self.begun_ns.is_none() {
            let status = dma.read_notifier(slot)?;
            match status >> 30 {
                0 if now.wrapping_sub(self.start_ns) < 2_000_000_000 => return Ok(None),
                0 => return Err(Error::Timeout),
                3 => return Err(Error::Fault),
                _ if self.mode == Mode::Fifo && status & 512 != 0 => return Err(Error::Fault),
                _ => self.begun_ns = Some(now),
            }
        }
        let lo = dma.read_notifier(slot + 8)?;
        let hi = dma.read_notifier(slot + 12)?;
        let stamp = u64::from(lo) | (u64::from(hi) << 32);
        if lo != 1
            && hi < 1 << 29
            && stamp > previous
            && lo == dma.read_notifier(slot + 8)?
            && hi == dma.read_notifier(slot + 12)?
        {
            return Ok(Some(stamp));
        }
        if now.wrapping_sub(self.begun_ns.unwrap_or(now)) >= 1_000_000_000 {
            return Err(Error::Timeout);
        }
        Ok(None)
    }
}

/// Conservative sleep before re-checking the C67E flip notifier during active
/// scan. Leaves a 48-line margin before vblank so flip retirement latency stays
/// within a single 250 us poll while avoiding dozens of mid-frame hrtimer wakes.
pub const fn flip_sleep_us(raw_line: u32, vdisplay: u32, htotal: u32, pixel_hz: u32) -> u64 {
    if raw_line & 0x8000 != 0 || pixel_hz == 0 || htotal == 0 {
        return 250;
    }
    let line = raw_line & 0x7fff;
    let margin = 48;
    if line + margin >= vdisplay {
        return 250;
    }
    let remaining = (vdisplay - margin - line) as u64;
    let us = remaining.saturating_mul(htotal as u64).saturating_mul(1_000_000) / pixel_hz as u64;
    if us < 250 {
        250
    } else if us > 8000 {
        8000
    } else {
        us
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    #[test]
    fn rejects_bad_geometry_and_contexts() {
        for (w, h, stride, layout, length) in [
            (0, 1, 64, Layout::Linear, 4096),
            (u32::MAX, 1, 64, Layout::Linear, 4096),
            (64, 16, 192, Layout::Linear, 4096),
            (1, 16, 65, Layout::Linear, 4096),
            (1, 16, 524288, Layout::Linear, 4096 * 4096),
            (1, 1, 64, Layout::BlockLinear(6), 65536),
            (1280, 720, 5120, Layout::BlockLinear(4), 5120 * 720),
        ] {
            assert_eq!(
                Surface::new(w, h, stride, layout, length),
                Err(Error::Invalid)
            );
        }
        let surface = Surface::new(1366, 768, 5632, Layout::Linear, 5632 * 768).unwrap();
        assert!(Plane::new(32, 1).is_err());
        assert!(Plane::new(0, 0).is_err());
        let plane = Plane::new(7, 9).unwrap();
        assert!(plane.primary(surface, 7, None, 0, 1).is_err());
        assert!(plane.primary(surface, 7, Some(0), 0, 1 << 7).is_err());
        let comp = plane.primary(surface, 7, Some(0xc240_0020), 0, 1 << 7).unwrap();
        assert!(comp[1..77].chunks_exact(2).any(|w| w == [method(0x2ec), 0xff0]));
        assert!(comp[1..77].chunks_exact(2).any(|w| w == [method(0x440), (1029 << 8) | 8]));
        assert!(comp[1..77].chunks_exact(2).any(|w| w == [method(0x444), 0xc240_0020]));
        assert!(plane.flip(surface, 0, 0, Mode::Fifo).is_err());
        assert!(plane.flip(surface, 1, 1, Mode::Fifo).is_err());
        assert!(plane.flip(surface, 1, 4096, Mode::Fifo).is_err());
        assert_eq!(plane.flip(surface, 1, 4080, Mode::Fifo).unwrap()[6], 88);
    }

    #[derive(Default)]
    struct Transport {
        get: u32,
        slot: u32,
        sample: [u32; 4],
        torn: bool,
        puts: [u32; 4],
        count: usize,
        jump: Option<u32>,
        fail_put: bool,
    }

    impl Dma for Transport {
        fn get(&mut self) -> Result<u32, Error> {
            Ok(self.get)
        }
        fn write_ring(&mut self, offset: u32, words: &[u32]) -> Result<(), Error> {
            assert_eq!(self.sample, ARMED);
            if words == [0x20000000] {
                self.jump = Some(offset);
            } else {
                assert_eq!(words[18], self.slot);
                assert!(offset + 100 <= 4092);
            }
            Ok(())
        }
        fn arm(&mut self, slot: u32, initial: [u32; 4]) -> Result<(), Error> {
            self.slot = slot;
            self.sample = initial;
            Ok(())
        }
        fn put(&mut self, offset: u32) -> Result<(), Error> {
            self.puts[self.count] = offset;
            self.count += 1;
            if self.fail_put {
                return Err(Error::Io);
            }
            Ok(())
        }
        fn read_notifier(&mut self, offset: u32) -> Result<u32, Error> {
            let index = (offset - self.slot) as usize / 4;
            if self.torn && index == 3 {
                self.sample[2] += 1;
                self.torn = false;
            }
            Ok(self.sample[index])
        }
    }

    #[derive(Debug, PartialEq)]
    struct Pin<'a>(&'a Cell<u32>);

    impl Drop for Pin<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn frame(context: u32, count: &Cell<u32>) -> Frame<Pin<'_>> {
        let surface = Surface::new(1280, 720, 5120, Layout::BlockLinear(4), 3932160).unwrap();
        Frame::new(surface, context, Pin(count)).unwrap()
    }

    #[test]
    fn wrap_and_completion_require_a_fresh_coherent_stamp() {
        let drops = Cell::new(0);
        let mut window = Window::adopt(Plane::new(2, 9).unwrap(), frame(7, &drops), 4092, 42);
        let mut dma = Transport {
            get: 124,
            ..Default::default()
        };
        window
            .submit(&mut dma, frame(8, &drops), Mode::Fifo, 0)
            .unwrap();
        assert_eq!(dma.slot, 1088);
        assert_eq!(dma.jump, Some(4092));
        assert_eq!(dma.puts[..2], [0, 100]);
        dma.get = 100;
        assert_eq!(window.poll(&mut dma, 2), Ok(None));
        for (lo, hi) in [(1, 0), (43, u32::MAX), (43, 1 << 29), (42, 0)] {
            dma.sample = [1 << 30, 0, lo, hi];
            assert_eq!(window.poll(&mut dma, 3), Ok(None));
        }
        dma.sample = [1 << 30, 0, 43, 0];
        dma.torn = true;
        assert_eq!(window.poll(&mut dma, 4), Ok(None));
        assert_eq!(drops.get(), 0);
        let (stamp, retired) = window.poll(&mut dma, 5).unwrap().unwrap();
        assert_eq!(stamp, 44);
        drop(retired);
        assert_eq!(drops.get(), 1);
        window
            .submit(&mut dma, frame(7, &drops), Mode::Immediate, 6)
            .unwrap();
        assert_eq!(dma.slot, 1104);
        dma.sample = [(2 << 30) | 512, 0, 45, 0];
        assert_eq!(window.poll(&mut dma, 7).unwrap().unwrap().0, 45);
        assert_eq!(drops.get(), 2);
        window.after_stop();
        assert_eq!(drops.get(), 3);
    }

    #[test]
    fn ring_full_or_unaligned_never_publishes() {
        assert_eq!(reserve(0, 120), Err(Error::Busy));
        assert_eq!(reserve(4092, 120), Err(Error::Busy));
        assert_eq!(reserve(4000, 4092), Err(Error::Busy));
        assert_eq!(reserve(3992, 0), Ok((3992, 4092)));
        assert_eq!(reserve(0, 4096), Err(Error::Invalid));
        assert_eq!(reserve(3, 0), Err(Error::Invalid));
    }

    #[test]
    fn uncertain_publication_or_fault_holds_both_pins_until_stop() {
        for (fail_put, status, expected) in [
            (true, 0, Error::Io),
            (false, 0, Error::Timeout),
            (false, 3 << 30, Error::Fault),
            (false, (1 << 30) | 512, Error::Fault),
            (false, 1 << 30, Error::Timeout),
        ] {
            let drops = Cell::new(0);
            let mut dma = Transport {
                fail_put,
                ..Default::default()
            };
            let mut window = Window::adopt(Plane::new(0, 9).unwrap(), frame(7, &drops), 0, 0);
            let submitted = window.submit(&mut dma, frame(8, &drops), Mode::Fifo, 0);
            if fail_put {
                assert_eq!(submitted, Err(expected));
            } else {
                submitted.unwrap();
                dma.sample[0] = status;
                if status == 1 << 30 {
                    assert_eq!(window.poll(&mut dma, 10), Ok(None));
                }
                assert_eq!(window.poll(&mut dma, 2_000_000_000), Err(expected));
            }
            dma.sample = [1 << 30, 0, 33, 0];
            assert_eq!(window.poll(&mut dma, 2_000_000_001), Err(Error::Fault));
            assert_eq!(drops.get(), 0);
            window.after_stop();
            assert_eq!(drops.get(), 2);
        }
    }

    #[test]
    fn flip_sleep_backs_off_during_active_scan_and_tightens_near_vblank() {
        // RF10T 1920x1280 @ 60 Hz: htotal=2080, pixel_hz=164_820_000 (~12.62 us/line).
        assert_eq!(flip_sleep_us(0x8010, 1280, 2080, 164_820_000), 250);
        assert_eq!(flip_sleep_us(1240, 1280, 2080, 164_820_000), 250);
        assert_eq!(flip_sleep_us(1232, 1280, 2080, 164_820_000), 250);
        assert_eq!(flip_sleep_us(100, 1280, 2080, 164_820_000), 8000);
        let mid = flip_sleep_us(1000, 1280, 2080, 164_820_000);
        assert!((2800..=3000).contains(&mid), "mid={mid}");
        assert_eq!(flip_sleep_us(100, 1280, 2080, 0), 250);
    }

    #[test]
    fn ten_bit_formats_encode_c67e_surface_codes() {
        let base = Surface::new(1920, 1080, 7680, Layout::Linear, 16 << 20).unwrap();
        let plane = Plane::new(0, 9).unwrap();
        let w8 = plane.flip(base, 7, 1024, Mode::Fifo).unwrap();
        let w10r = plane
            .flip(base.with_format(Format::Xrgb2101010), 7, 1024, Mode::Fifo)
            .unwrap();
        let w10b = plane
            .flip(base.with_format(Format::Xbgr2101010), 7, 1024, Mode::Fifo)
            .unwrap();
        assert_eq!(w8[8], 0xcf);
        assert_eq!(w10r[8], 0xdf);
        assert_eq!(w10b[8], 0xd1);
        assert_eq!(Format::from_code(0), Format::Xrgb8888);
        assert_eq!(Format::from_code(1), Format::Xrgb2101010);
        assert_eq!(Format::from_code(2), Format::Xbgr2101010);
    }
}
