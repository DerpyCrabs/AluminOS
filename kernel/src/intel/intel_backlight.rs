//! Intel Display 14/20/30 eDP DDI A AUX backlight & OLED luminance controller.
//!
//! Enforces a safe minimum 5-nit default on VESA eDP 1.4b+/1.5 luminance OLED
//! panels (such as ThinkPad X1 Carbon Gen 14's 2880x1800 OLED on Panther Lake)
//! so static boot/desktop imagery never risks burn-in.
#![forbid(unsafe_code)]

use aluminos_display::displayport::{
    self, BacklightProtocol, DEFAULT_OLED_NITS, EdpBacklightCaps, ReadError,
};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::intel_guc_upload::Bus;

const DC_STATE_EN: u32 = 0x45504;
const DC_MASK: u32 = (1 << 30) | 0xb;
const PWR_WELL_CTL2: u32 = 0x45404;
const PW1_REQUEST: u32 = 1 << 1;
const PW1_STATE: u32 = 1 << 0;
const PP_STATUS: u32 = 0xc7200;
const PP_ON: u32 = 1 << 31;
const PP_CONTROL: u32 = 0xc7204;
const EDP_FORCE_VDD: u32 = 1 << 3;
const DDI_AUX_CTL_A_XE1: u32 = 0x64010;
const DDI_AUX_CTL_A_XE2: u32 = 0x16fa10;
const BUSY: u32 = 1 << 31;
const DONE: u32 = 1 << 30;
const TIMEOUT: u32 = 1 << 28;
const RECEIVE_ERROR: u32 = 1 << 25;
const POWER_REQUEST: u32 = 1 << 19;
const POWER_STATUS: u32 = 1 << 18;

pub const fn aux_ctl_for(pci_id: u16) -> u32 {
    if pci_id == 0xb080 {
        DDI_AUX_CTL_A_XE2
    } else {
        DDI_AUX_CTL_A_XE1
    }
}

static BACKLIGHT_AVAILABLE: AtomicBool = AtomicBool::new(false);
static CURRENT_NITS: AtomicU32 = AtomicU32::new(DEFAULT_OLED_NITS);
static PENDING_APPLY: AtomicBool = AtomicBool::new(false);
static BACKLIGHT_GENERATION: AtomicU32 = AtomicU32::new(0);
static STEP_UP_COUNT: AtomicU32 = AtomicU32::new(0);
static STEP_DOWN_COUNT: AtomicU32 = AtomicU32::new(0);
static APPLY_OK_COUNT: AtomicU32 = AtomicU32::new(0);
static APPLY_ERR_COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_ERR_CODE: AtomicU32 = AtomicU32::new(0);

pub fn diagnostics() -> (u32, u32, u32, u32, u32) {
    (
        STEP_UP_COUNT.load(Ordering::Acquire),
        STEP_DOWN_COUNT.load(Ordering::Acquire),
        APPLY_OK_COUNT.load(Ordering::Acquire),
        APPLY_ERR_COUNT.load(Ordering::Acquire),
        LAST_ERR_CODE.load(Ordering::Acquire),
    )
}

pub fn mark_available(nits: u32) {
    CURRENT_NITS.store(
        nits.clamp(displayport::OLED_MIN_NITS, displayport::OLED_MAX_NITS),
        Ordering::Release,
    );
    BACKLIGHT_AVAILABLE.store(true, Ordering::Release);
}

pub fn request_step(up: bool) {
    if up {
        STEP_UP_COUNT.fetch_add(1, Ordering::Relaxed);
    } else {
        STEP_DOWN_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    let _ = CURRENT_NITS.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
        Some(displayport::step_oled_nits(cur, up))
    });
    PENDING_APPLY.store(true, Ordering::Release);
    BACKLIGHT_GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub fn generation() -> u32 {
    BACKLIGHT_GENERATION.load(Ordering::Acquire)
}

pub fn percent() -> u8 {
    let nits = current_nits();
    let steps = displayport::OLED_STEPS_NITS;
    let idx = steps.iter().position(|&s| s >= nits).unwrap_or(steps.len() - 1);
    if idx == 0 {
        return 5;
    }
    let max_idx = steps.len().saturating_sub(1).max(1);
    ((idx * 100 + max_idx / 2) / max_idx).min(100) as u8
}

pub fn has_pending() -> bool {
    BACKLIGHT_AVAILABLE.load(Ordering::Acquire)
        && PENDING_APPLY.load(Ordering::Acquire)
}

pub fn observe_event(event: aluminos_input::Event) {
    use aluminos_input::{Event, Key, KeyState, MediaKey};
    if let Event::Key {
        key: Key::Media(key),
        state: KeyState::Pressed | KeyState::Repeat,
    } = event
    {
        match key {
            MediaKey::BrightnessUp => request_step(true),
            MediaKey::BrightnessDown => request_step(false),
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Io(E),
    Unavailable(u32),
    Busy,
    Size,
    Status(u32),
    Timeout,
    UnsupportedPanel,
    Reply(ReadError<()>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacklightInfo {
    pub caps: EdpBacklightCaps,
    pub protocol: BacklightProtocol,
    pub previous_millinits: Option<u32>,
    pub applied_millinits: u32,
}

pub fn is_available() -> bool {
    BACKLIGHT_AVAILABLE.load(Ordering::Acquire)
}

pub fn current_nits() -> u32 {
    CURRENT_NITS.load(Ordering::Acquire)
}

fn wait_until<B: Bus>(
    bus: &mut B,
    mut ready: impl FnMut(&mut B) -> Result<bool, Error<B::Fault>>,
    timeout_ns: u64,
) -> Result<(), Error<B::Fault>> {
    let start = bus.now_ns();
    for _ in 0..1_000_000 {
        if ready(bus)? {
            return Ok(());
        }
        if bus.now_ns().wrapping_sub(start) >= timeout_ns {
            break;
        }
        bus.relax();
    }
    Err(Error::Timeout)
}

fn delay_us<B: Bus>(bus: &mut B, us: u64) -> Result<(), Error<B::Fault>> {
    let start = bus.now_ns();
    let target = us * 1000;
    wait_until(
        bus,
        |b| Ok(b.now_ns().wrapping_sub(start) >= target),
        target + 2_000_000,
    )
}

/// Temporarily wake Display DC5/DC6, eDP AUX VDD (if panel power is off), and
/// DDI A AUX power for bounded AUX transactions.
fn with_aux_a_power<B: Bus, T>(
    bus: &mut B,
    aux_ctl: u32,
    operation: impl FnOnce(&mut B) -> Result<T, Error<B::Fault>>,
) -> Result<T, Error<B::Fault>> {
    let dc_before = bus.read(DC_STATE_EN).map_err(Error::Io)?;
    if dc_before == u32::MAX {
        return Err(Error::Unavailable(DC_STATE_EN));
    }
    let cleared_dc = dc_before & DC_MASK != 0;
    if cleared_dc {
        let target = dc_before & !DC_MASK;
        bus.write(DC_STATE_EN, target).map_err(Error::Io)?;
        let mut stable = 0u32;
        for _ in 0..100 {
            let v = bus.read(DC_STATE_EN).map_err(Error::Io)?;
            if v == u32::MAX {
                return Err(Error::Unavailable(DC_STATE_EN));
            }
            if v & DC_MASK == 0 {
                stable += 1;
                if stable >= 7 {
                    break;
                }
            } else {
                stable = 0;
                bus.write(DC_STATE_EN, target).map_err(Error::Io)?;
            }
            bus.relax();
        }
        if stable < 7 {
            return Err(Error::Timeout);
        }
    }

    let pw_before = bus.read(PWR_WELL_CTL2).map_err(Error::Io)?;
    let acquired_pw1 = pw_before != u32::MAX && pw_before & PW1_STATE == 0;
    if acquired_pw1 {
        bus.write(PWR_WELL_CTL2, pw_before | PW1_REQUEST)
            .map_err(Error::Io)?;
        let _ = wait_until(
            bus,
            |b| {
                let v = b.read(PWR_WELL_CTL2).map_err(Error::Io)?;
                Ok(v != u32::MAX && v & PW1_STATE != 0)
            },
            10_000_000,
        );
    }

    // If eDP panel power is currently off (e.g. after Linux xe unbind in VFIO),
    // force AUX VDD only (without enabling backlight) so DPCD AUX can respond.
    let pp_status = bus.read(PP_STATUS).map_err(Error::Io)?;
    let pp_ctrl_before = bus.read(PP_CONTROL).map_err(Error::Io)?;
    let forced_vdd = pp_status != u32::MAX
        && pp_ctrl_before != u32::MAX
        && (pp_status & PP_ON == 0)
        && (pp_ctrl_before & EDP_FORCE_VDD == 0);
    if forced_vdd {
        bus.write(PP_CONTROL, pp_ctrl_before | EDP_FORCE_VDD)
            .map_err(Error::Io)?;
        let _ = bus.read(PP_CONTROL);
        // Panel T1+T3 VDD-to-AUX settle (~200 ms max on eDP panels; bounded 120 ms).
        let _ = delay_us(bus, 120_000);
    }

    let ctl_before = bus.read(aux_ctl).map_err(Error::Io)?;
    if ctl_before == u32::MAX {
        if forced_vdd {
            let _ = bus.write(PP_CONTROL, pp_ctrl_before);
        }
        if acquired_pw1 {
            let _ = bus.write(PWR_WELL_CTL2, pw_before);
        }
        if cleared_dc {
            let _ = bus.write(DC_STATE_EN, dc_before);
        }
        return Err(Error::Unavailable(aux_ctl));
    }
    let acquired_aux_power = ctl_before & POWER_REQUEST == 0;
    if acquired_aux_power {
        bus.write(aux_ctl, ctl_before | POWER_REQUEST)
            .map_err(Error::Io)?;
        // Display 14/20/30: wait for POWER_STATUS (bit 18), or bounded 600us settle.
        let start = bus.now_ns();
        let _ = wait_until(
            bus,
            |b| {
                let v = b.read(aux_ctl).map_err(Error::Io)?;
                if v == u32::MAX {
                    return Err(Error::Unavailable(aux_ctl));
                }
                Ok(v & POWER_STATUS != 0 || b.now_ns().wrapping_sub(start) >= 600_000)
            },
            2_000_000,
        );
    }

    let result = operation(bus);

    if acquired_aux_power {
        if let Ok(cur) = bus.read(aux_ctl) {
            if cur != u32::MAX && cur & BUSY == 0 {
                let _ = bus.write(aux_ctl, cur & !POWER_REQUEST);
            }
        }
    }
    if forced_vdd {
        let _ = bus.write(PP_CONTROL, pp_ctrl_before);
    }
    if acquired_pw1 {
        let _ = bus.write(PWR_WELL_CTL2, pw_before);
    }
    if cleared_dc {
        let _ = bus.write(DC_STATE_EN, dc_before);
    }
    result
}

/// One raw DDI A AUX transaction on `aux_ctl` (`0x64010` on Display 14, `0x16fa10` on Display 20/30).
pub fn aux_a_exchange_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
    send: &[u8],
    recv: &mut [u8],
) -> Result<usize, Error<B::Fault>> {
    if !(1..=20).contains(&send.len()) || !(1..=20).contains(&recv.len()) {
        return Err(Error::Size);
    }
    let mut before = bus.read(aux_ctl).map_err(Error::Io)?;
    if before == u32::MAX || before & POWER_REQUEST == 0 {
        return Err(Error::Unavailable(before));
    }
    if before & BUSY != 0 {
        let wait_start = bus.now_ns();
        for _ in 0..100_000 {
            before = bus.read(aux_ctl).map_err(Error::Io)?;
            if before == u32::MAX {
                return Err(Error::Unavailable(aux_ctl));
            }
            if before & BUSY == 0 {
                break;
            }
            if bus.now_ns().wrapping_sub(wait_start) >= 10_000_000 {
                return Err(Error::Busy);
            }
            bus.relax();
        }
        if before & BUSY != 0 {
            return Err(Error::Busy);
        }
    }
    for (i, chunk) in send.chunks(4).enumerate() {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        bus.write(aux_ctl + 4 + 4 * i as u32, u32::from_be_bytes(word))
            .map_err(Error::Io)?;
    }
    let clear = DONE | TIMEOUT | RECEIVE_ERROR;
    bus.write(
        aux_ctl,
        BUSY | clear
            | POWER_REQUEST
            | (3 << 26)
            | ((send.len() as u32) << 20)
            | (17 << 5)
            | 31,
    )
    .map_err(Error::Io)?;
    let start = bus.now_ns();
    for _ in 0..100_000 {
        let status = bus.read(aux_ctl).map_err(Error::Io)?;
        if status == u32::MAX {
            return Err(Error::Unavailable(aux_ctl));
        }
        if status & BUSY == 0 {
            bus.write(aux_ctl, status | clear).map_err(Error::Io)?;
            if status & clear != DONE {
                return Err(Error::Status(status));
            }
            let n = ((status >> 20) & 31) as usize;
            if n == 0 || n > recv.len() {
                return Err(Error::Size);
            }
            for (i, chunk) in recv[..n].chunks_mut(4).enumerate() {
                let word = bus
                    .read(aux_ctl + 4 + 4 * i as u32)
                    .map_err(Error::Io)?
                    .to_be_bytes();
                chunk.copy_from_slice(&word[..chunk.len()]);
            }
            return Ok(n);
        }
        if bus.now_ns().wrapping_sub(start) >= 10_000_000 {
            break;
        }
        bus.relax();
    }
    Err(Error::Timeout)
}

fn with_defer_retry<B: Bus, T>(
    bus: &mut B,
    mut op: impl FnMut(&mut B) -> Result<T, ReadError<Error<B::Fault>>>,
) -> Result<T, Error<B::Fault>> {
    for _ in 0..7 {
        match op(bus) {
            Ok(v) => return Ok(v),
            Err(ReadError::Defer) => delay_us(bus, 400)?,
            Err(ReadError::Transport(e)) => return Err(e),
            Err(ReadError::Bounds) => return Err(Error::Reply(ReadError::Bounds)),
            Err(ReadError::Nack) => return Err(Error::Reply(ReadError::Nack)),
            Err(ReadError::InvalidReply) => return Err(Error::Reply(ReadError::InvalidReply)),
        }
    }
    Err(Error::Timeout)
}

/// Probe the eDP panel over DDI A AUX and immediately program minimum safe
/// brightness (5 nits = 5000 millinits for OLED luminance panels).
pub fn enforce_default_edp_backlight_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
) -> Result<BacklightInfo, Error<B::Fault>> {
    let info = with_aux_a_power(bus, aux_ctl, |bus| {
        let caps = with_defer_retry(bus, |b| {
            displayport::read_edp_backlight_caps(|tx, rx| aux_a_exchange_at(b, aux_ctl, tx, rx))
        })?
        .ok_or(Error::UnsupportedPanel)?;
        let protocol = caps.protocol().ok_or(Error::UnsupportedPanel)?;
        match protocol {
            BacklightProtocol::LuminanceMillinits => {
                let previous = with_defer_retry(bus, |b| {
                    displayport::read_edp_luminance_millinits(|tx, rx| {
                        aux_a_exchange_at(b, aux_ctl, tx, rx)
                    })
                })
                .ok();
                let target_millinits = match previous {
                    Some(prev)
                        if prev >= 5_000
                            && prev <= displayport::OLED_MAX_NITS * 1000 =>
                    {
                        prev
                    }
                    _ => DEFAULT_OLED_NITS * 1000,
                };
                let applied = with_defer_retry(bus, |b| {
                    displayport::write_edp_luminance_millinits(target_millinits, |tx, rx| {
                        aux_a_exchange_at(b, aux_ctl, tx, rx)
                    })
                })?;
                Ok(BacklightInfo {
                    caps,
                    protocol,
                    previous_millinits: previous,
                    applied_millinits: applied,
                })
            }
            BacklightProtocol::AuxPwm16 | BacklightProtocol::AuxPwm8 => {
                // Safe dim minimum (~2% PWM) for non-luminance AUX panels.
                with_defer_retry(bus, |b| {
                    displayport::write_edp_aux_brightness(protocol, 1310, |tx, rx| {
                        aux_a_exchange_at(b, aux_ctl, tx, rx)
                    })
                })?;
                Ok(BacklightInfo {
                    caps,
                    protocol,
                    previous_millinits: None,
                    applied_millinits: DEFAULT_OLED_NITS * 1000,
                })
            }
        }
    })?;
    BACKLIGHT_AVAILABLE.store(true, Ordering::Release);
    CURRENT_NITS.store((info.applied_millinits / 1000).max(displayport::OLED_MIN_NITS), Ordering::Release);
    Ok(info)
}

/// Set eDP panel brightness to `nits` (clamped safely to `OLED_MIN_NITS..=OLED_MAX_NITS`).
pub fn set_edp_backlight_nits_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
    nits: u32,
) -> Result<u32, Error<B::Fault>> {
    let clamped_nits = nits.clamp(displayport::OLED_MIN_NITS, displayport::OLED_MAX_NITS);
    let applied_nits = with_aux_a_power(bus, aux_ctl, |bus| {
        let caps = with_defer_retry(bus, |b| {
            displayport::read_edp_backlight_caps(|tx, rx| aux_a_exchange_at(b, aux_ctl, tx, rx))
        })?
        .ok_or(Error::UnsupportedPanel)?;
        let protocol = caps.protocol().ok_or(Error::UnsupportedPanel)?;
        match protocol {
            BacklightProtocol::LuminanceMillinits => {
                let applied_mn = with_defer_retry(bus, |b| {
                    displayport::write_edp_luminance_millinits(clamped_nits * 1000, |tx, rx| {
                        aux_a_exchange_at(b, aux_ctl, tx, rx)
                    })
                })?;
                Ok(applied_mn / 1000)
            }
            BacklightProtocol::AuxPwm16 | BacklightProtocol::AuxPwm8 => {
                let span = displayport::OLED_MAX_NITS - displayport::OLED_MIN_NITS;
                let frac = ((u64::from(clamped_nits - displayport::OLED_MIN_NITS) * 65535) / u64::from(span)) as u16;
                with_defer_retry(bus, |b| {
                    displayport::write_edp_aux_brightness(protocol, frac.max(1310), |tx, rx| {
                        aux_a_exchange_at(b, aux_ctl, tx, rx)
                    })
                })?;
                Ok(clamped_nits)
            }
        }
    })?;
    BACKLIGHT_AVAILABLE.store(true, Ordering::Release);
    CURRENT_NITS.store(applied_nits.max(displayport::OLED_MIN_NITS), Ordering::Release);
    Ok(applied_nits)
}

#[cfg(not(test))]
struct BacklightBus<'a> {
    device: &'a crate::pci_device::Device<'a>,
    window: Option<crate::pci_device::Bar<'a>>,
    base: u64,
    host: &'a crate::acpi_host::BootstrapHost,
}

#[cfg(not(test))]
impl<'a> BacklightBus<'a> {
    fn new(
        device: &'a crate::pci_device::Device<'a>,
        host: &'a crate::acpi_host::BootstrapHost,
    ) -> Self {
        Self {
            device,
            window: None,
            base: 0,
            host,
        }
    }

    fn window(
        &mut self,
        offset: u32,
    ) -> Result<(&mut crate::pci_device::Bar<'a>, usize), aluminos_acpi::host::HostError> {
        let base = u64::from(offset & !0xffff);
        if self.window.is_none() || self.base != base {
            self.window.take();
            self.window = Some(self.device.bar_window(0, base, 65536)?);
            self.base = base;
        }
        Ok((self.window.as_mut().unwrap(), (offset & 0xffff) as usize))
    }
}

#[cfg(not(test))]
impl Bus for BacklightBus<'_> {
    type Fault = aluminos_acpi::host::HostError;

    fn read(&mut self, register: u32) -> Result<u32, Self::Fault> {
        let (bar, off) = self.window(register)?;
        bar.read32(off)
    }

    fn write(&mut self, register: u32, value: u32) -> Result<(), Self::Fault> {
        let (bar, off) = self.window(register)?;
        bar.write32(off, value)
    }

    fn publish(&mut self) {
        crate::arch::dma::publish();
    }

    fn now_ns(&mut self) -> u64 {
        use aluminos_acpi::host::Host;
        self.host.now_ns()
    }

    fn relax(&mut self) {
        core::hint::spin_loop();
    }
}

/// Apply minimum 5-nit OLED backlight immediately on an owned Intel GPU BAR0.
#[cfg(not(test))]
pub fn apply_default_on_device(
    device: &crate::pci_device::Device<'_>,
    host: &crate::acpi_host::BootstrapHost,
) -> Result<BacklightInfo, Error<aluminos_acpi::host::HostError>> {
    device.enable_memory().map_err(Error::Io)?;
    let pci_id = (device
        .config_read(0, aluminos_acpi::host::Width::U32)
        .map_err(Error::Io)?
        >> 16) as u16;
    let aux_ctl = aux_ctl_for(pci_id);
    let mut bus = BacklightBus::new(device, host);
    super::intel_dmc::with_wakelock(&mut bus, pci_id == 0xb080, |bus| {
        enforce_default_edp_backlight_at(bus, aux_ctl)
    })
}

/// Drain any queued brightness adjustments on the GPU owner's home thread.
#[cfg(not(test))]
pub fn service_pending(
    device: &crate::pci_device::Device<'_>,
    host: &crate::acpi_host::BootstrapHost,
) {
    if !PENDING_APPLY.swap(false, Ordering::AcqRel) {
        return;
    }
    let target = current_nits();
    let Ok(id_word) = device.config_read(0, aluminos_acpi::host::Width::U32) else {
        return;
    };
    let pci_id = (id_word >> 16) as u16;
    let aux_ctl = aux_ctl_for(pci_id);
    // Memory decode is already enabled on the owned GPU; calling enable_memory()
    // here would reject live bus-mastered DMA via dma_off().
    let mut bus = BacklightBus::new(device, host);
    match super::intel_dmc::with_wakelock(&mut bus, pci_id == 0xb080, |bus| {
        set_edp_backlight_nits_at(bus, aux_ctl, target)
    }) {
        Ok(applied) => {
            APPLY_OK_COUNT.fetch_add(1, Ordering::Relaxed);
            LAST_ERR_CODE.store(0, Ordering::Release);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: Intel eDP backlight updated nits={applied}"
            ));
        }
        Err(error) => {
            APPLY_ERR_COUNT.fetch_add(1, Ordering::Relaxed);
            let code = match &error {
                Error::Io(_) => 1,
                Error::Unavailable(_) => 2,
                Error::Busy => 3,
                Error::Size => 4,
                Error::Status(s) => 0x1000_0000 | (*s & 0x0fff_ffff),
                Error::Timeout => 5,
                Error::UnsupportedPanel => 6,
                Error::Reply(_) => 7,
            };
            LAST_ERR_CODE.store(code, Ordering::Release);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: Intel eDP backlight failed target={target} err={error:?}"
            ));
        }
    }
}
