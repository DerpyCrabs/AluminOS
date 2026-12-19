//! Progressive timings and retained scanout buffers for the Intel display engine.
#![forbid(unsafe_code)]

use crate::derpl_bridge::intel_display_ctrl as idc;
use alloc::vec::Vec;
use aluminos_display::{displayport::Link, edid::Timing};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Clock,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    A,
    B,
}

impl Pipe {
    pub fn available(dfsm: u32) -> impl Iterator<Item = Self> {
        let mask = idc::idc_pipes(dfsm);
        [Self::A, Self::B]
            .into_iter()
            .filter(move |pipe| mask & (1 << pipe.index()) != 0)
    }
    pub const fn index(self) -> u32 {
        self as u32
    }
    pub const fn offset(self) -> u32 {
        self.index() * 0x1000
    }
}

fn mode_args(m: Timing) -> idc::Mode {
    idc::Mode {
        hz: m.pixel_clock_hz,
        width: m.width,
        height: m.height,
        htotal: m.htotal,
        vtotal: m.vtotal,
        hs: m.hsync_start,
        he: m.hsync_end,
        vs: m.vsync_start,
        ve: m.vsync_end,
        hpos: m.hsync_positive,
        vpos: m.vsync_positive,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings {
    mode: idc::Mode,
    hdmi: bool,
    fits: bool,
}

impl Timings {
    pub fn new(mode: Timing) -> Result<Self, Error> {
        let m = mode_args(mode);
        let t = idc::idc_timing(m, SCANOUT_BYTES as u64);
        match t.error {
            0 => Ok(Self {
                mode: m,
                hdmi: t.hdmi,
                fits: t.fits,
            }),
            1 => Err(Error::Clock),
            2 => Err(Error::Horizontal),
            _ => Err(Error::Vertical),
        }
    }

    pub(super) fn mode(self) -> idc::Mode {
        self.mode
    }

    #[allow(dead_code)]
    pub fn line_time(self) -> Option<u32> {
        let ticks = idc::idc_timing(self.mode, u64::MAX).ticks;
        (ticks != 0).then_some(ticks)
    }

    #[allow(dead_code)]
    fn watermark(self, latency_us: u32, allocation: u32, tiled: bool) -> Option<u32> {
        let m = idc::MemoryTiming {
            width: self.mode.width,
            htotal: self.mode.htotal,
            hz: self.mode.hz,
            allocation,
            tiled,
            ..Default::default()
        };
        let value = idc::idc_watermark(m, latency_us);
        (value != 0).then_some(value)
    }

    #[allow(dead_code)]
    pub fn linear_watermark(self, latency_us: u32, allocation: u32) -> Option<u32> {
        self.watermark(latency_us, allocation, false)
    }

    #[allow(dead_code)]
    pub fn tile4_watermark(self, latency_us: u32, allocation: u32) -> Option<u32> {
        self.watermark(latency_us, allocation, true)
    }

    #[allow(dead_code)]
    pub fn hdmi_b_function(self) -> u32 {
        idc::idc_timing(self.mode, u64::MAX).function
    }

    #[allow(dead_code)]
    pub fn registers(self, pipe: Pipe) -> [(u32, u32); 9] {
        core::array::from_fn(|i| {
            let a = idc::idc_pipe_step(self.mode, pipe.index(), i as u32 + 1);
            (a.reg, a.value)
        })
    }

    pub fn linear_plane(self, capacity: usize) -> Option<(u32, u32)> {
        let t = idc::idc_timing(self.mode, capacity as u64);
        (t.pitch != 0).then_some((t.size, t.pitch))
    }

    pub fn fits_scanout(self) -> bool {
        self.fits
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct TmdsDividers {
    pub tx_shift: u8,
    pub multiplier: u16,
    pub quotient: u16,
    pub remainder: u16,
}

#[cfg_attr(not(test), allow(dead_code))]
impl TmdsDividers {
    pub fn for_clock(pixel_hz: u32) -> Option<Self> {
        let d = idc::idc_dividers(pixel_hz);
        (d.multiplier != 0).then_some(Self {
            tx_shift: d.shift as u8,
            multiplier: d.multiplier as u16,
            quotient: d.quotient as u16,
            remainder: d.remainder as u16,
        })
    }

    pub fn encode_feedback(&self, pll: &mut [u8; 20]) {
        let d = idc::Dividers {
            shift: self.tx_shift.into(),
            multiplier: self.multiplier.into(),
            quotient: self.quotient.into(),
            remainder: self.remainder.into(),
        };
        let mut image = idc::Image::default();
        image.bytes[..20].copy_from_slice(pll);
        pll.copy_from_slice(&idc::idc_feedback(d, image).bytes[..20]);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct HdmiPll {
    pub clock_khz: u32,
    pub pll: [u8; 20],
    pub cmn: u8,
    pub tx: u8,
}

impl HdmiPll {
    pub(super) fn image(&self) -> idc::Image {
        let mut bytes = [0; 22];
        bytes[..20].copy_from_slice(&self.pll);
        bytes[20..].copy_from_slice(&[self.cmn, self.tx]);
        idc::Image {
            khz: self.clock_khz,
            bytes,
        }
    }

    pub fn verify(&self, snapshot: &[u8; 22]) -> Result<(), (u16, u8, u8)> {
        let result = idc::idc_mismatch(
            self.image(),
            idc::Image {
                khz: self.clock_khz,
                bytes: *snapshot,
            },
        );
        if result.reg == 0 {
            Ok(())
        } else {
            Err((result.reg as u16, result.value as u8, result.extra as u8))
        }
    }

    pub fn for_timing(mode: Timing) -> Option<Self> {
        let image = idc::idc_hdmi(mode_args(mode));
        (image.khz != 0).then(|| Self {
            clock_khz: image.khz,
            pll: image.bytes[..20].try_into().unwrap(),
            cmn: image.bytes[20],
            tx: image.bytes[21],
        })
    }
}

pub fn select_mode(modes: impl IntoIterator<Item = Timing>) -> Option<(Timing, Timings, HdmiPll)> {
    modes.into_iter().find_map(|mode| {
        let timings = Timings::new(mode).ok()?;
        if !timings.hdmi {
            return None;
        }
        Some((mode, timings, HdmiPll::for_timing(mode)?))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpMode {
    pub mode: Timing,
    pub timings: Timings,
    pub stream_m_n: [u32; 4],
    pub pitch: u32,
    pub bytes: usize,
}

impl DpMode {
    fn plan(mode: Timing, link: Link, preferred: Option<Timing>) -> idc::DpPlan {
        let (rate, lanes) = link.dpcd();
        let link = idc::Link {
            rate: rate.into(),
            lanes: lanes.into(),
        };
        let (w, h) = preferred.map_or((0, 0), |m| (m.width, m.height));
        idc::idc_dp_mode(mode_args(mode), link, w, h)
    }

    fn from_plan(mode: Timing, plan: idc::DpPlan) -> Self {
        let r = plan.ratios;
        Self {
            mode,
            timings: Timings {
                mode: mode_args(mode),
                hdmi: plan.timing.hdmi,
                fits: plan.timing.fits,
            },
            stream_m_n: [r.data_m, r.data_n, r.link_m, r.link_n],
            pitch: plan.timing.pitch,
            bytes: plan.timing.bytes as usize,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(mode: Timing, link: Link) -> Option<Self> {
        let plan = Self::plan(mode, link, None);
        (plan.area != 0).then(|| Self::from_plan(mode, plan))
    }
}

pub fn dp_modes(
    modes: impl IntoIterator<Item = Timing>,
    preferred: Option<Timing>,
    link: Link,
    refresh_millihz: Option<u32>,
) -> Vec<DpMode> {
    let mut ranked = Vec::new();
    'candidate: for mode in modes {
        let plan = DpMode::plan(mode, link, preferred);
        if plan.area == 0 {
            continue;
        }
        let mut at = ranked.len();
        for (i, &(_, other)) in ranked.iter().enumerate() {
            match idc::idc_rank(
                plan,
                other,
                refresh_millihz.unwrap_or_default(),
                refresh_millihz.is_some(),
            ) {
                1 => {
                    at = i;
                    break;
                }
                2 => (),
                _ => continue 'candidate,
            }
        }
        ranked.insert(at, (mode, plan));
    }
    ranked
        .into_iter()
        .map(|(mode, plan)| DpMode::from_plan(mode, plan))
        .collect()
}

pub const CURSOR_GGTT: u32 = 0x0750_0000;
pub const CURSOR_BYTES: usize = 64 * 64 * 4;
pub const SCANOUT_GGTT: u32 = 0x0800_0000;
pub const SECOND_SCANOUT_GGTT: u32 = 0x0900_0000;
pub const SCANOUT_WIDTH: usize = 1920;
pub const SCANOUT_HEIGHT: usize = 1280;
pub const SCANOUT_PITCH: usize = SCANOUT_WIDTH * 4;
pub const SCANOUT_BYTES: usize = SCANOUT_PITCH * SCANOUT_HEIGHT;

pub fn initialize_cursor(bytes: &mut [u8]) {
    assert_eq!(bytes.len(), CURSOR_BYTES);
    for (i, pixel) in bytes.chunks_exact_mut(4).enumerate() {
        pixel.copy_from_slice(&idc::idc_cursor(i as u32 % 64, i as u32 / 64).to_le_bytes());
    }
}

pub fn initialize_scanout(bytes: &mut [u8], horizontal: bool) {
    assert_eq!(bytes.len(), SCANOUT_BYTES);
    for (y, row) in bytes.chunks_exact_mut(SCANOUT_PITCH).enumerate() {
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(
                &idc::idc_pixel(x as u32, y as u32, horizontal, 0)
                    .extra
                    .to_le_bytes(),
            );
        }
    }
}

pub fn expand_anv_frame(rgba: &[u8], output: &mut [u8]) {
    assert_eq!(rgba.len(), 96 * 64 * 4);
    assert_eq!(output.len(), SCANOUT_BYTES);
    for (y, row) in output.chunks_exact_mut(SCANOUT_PITCH).enumerate() {
        for (x, dst) in row.chunks_exact_mut(4).enumerate() {
            let index = idc::idc_pixel(x as u32, y as u32, false, 0).reg as usize * 4;
            let word = u32::from_le_bytes(rgba[index..index + 4].try_into().unwrap());
            dst.copy_from_slice(
                &idc::idc_pixel(x as u32, y as u32, false, word)
                    .value
                    .to_le_bytes(),
            );
        }
    }
}

#[test]
fn cursor_has_transparent_padding_and_separate_storage() {
    let mut bytes = [0xff; CURSOR_BYTES];
    initialize_cursor(&mut bytes);
    assert_eq!(&bytes[..4], &0xff101010u32.to_le_bytes());
    assert_eq!(&bytes[4 * (64 * 16 + 3)..][..4], &[255; 4]);
    assert!(bytes[32 * 64 * 4..].iter().all(|&b| b == 0));
    assert!(CURSOR_GGTT + CURSOR_BYTES as u32 <= SCANOUT_GGTT);
}
