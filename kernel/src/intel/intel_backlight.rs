//! DDI A AUX luminance and PWM control for eDP panels.
#![forbid(unsafe_code)]

use super::{intel_display_power as power, intel_guc_upload::Bus};
use crate::derpl_bridge::intel_display_ctrl as idc;
use aluminos_display::displayport::{
    BacklightProtocol, DEFAULT_OLED_NITS, EdpBacklightCaps, ReadError,
};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub fn aux_ctl_for(pci_id: u16) -> u32 {
    idc::idc_aux_ctl(pci_id)
}

// The owner may complete a write while an input interrupt queues the next step.
// Publish the request, flags and generation in one compare-and-exchange.
static LIGHT: AtomicU64 = AtomicU64::new(DEFAULT_OLED_NITS as u64);
const AVAILABLE: u64 = 1 << 30;
const PENDING: u64 = 1 << 31;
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

fn unpack(word: u64) -> idc::Light {
    idc::Light {
        nits: (word & (AVAILABLE - 1)) as u32,
        generation: (word >> 32) as u32,
        available: word & AVAILABLE != 0,
        pending: word & PENDING != 0,
        ..Default::default()
    }
}

fn light() -> idc::Light {
    unpack(LIGHT.load(Ordering::Acquire))
}

fn transition(event: u32, value: u32) -> idc::Light {
    let mut word = LIGHT.load(Ordering::Acquire);
    loop {
        let before = unpack(word);
        let mut next = idc::idc_light_state(before, event, value);
        if matches!(event, 4 | 6) && before.pending {
            next.nits = before.nits;
        }
        let packed = u64::from(next.nits)
            | (u64::from(next.generation) << 32)
            | (u64::from(next.available) * AVAILABLE)
            | (u64::from(next.pending) * PENDING);
        match LIGHT.compare_exchange_weak(word, packed, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                // Counters enter each transition at zero so the result is a delta.
                if next.up != 0 {
                    STEP_UP_COUNT.fetch_add(next.up, Ordering::Relaxed);
                }
                if next.down != 0 {
                    STEP_DOWN_COUNT.fetch_add(next.down, Ordering::Relaxed);
                }
                if next.ok != 0 {
                    APPLY_OK_COUNT.fetch_add(next.ok, Ordering::Relaxed);
                }
                if next.failed != 0 {
                    APPLY_ERR_COUNT.fetch_add(next.failed, Ordering::Relaxed);
                }
                if next.ok != 0 || next.failed != 0 {
                    LAST_ERR_CODE.store(next.last, Ordering::Release);
                }
                return before;
            }
            Err(observed) => word = observed,
        }
    }
}

pub fn mark_available(nits: u32) {
    transition(0, nits);
}
pub fn request_step(up: bool) {
    transition(if up { 1 } else { 2 }, 0);
}
pub fn generation() -> u32 {
    light().generation
}
pub fn percent() -> u8 {
    idc::idc_percent(current_nits()) as u8
}
pub fn has_pending() -> bool {
    let s = light();
    s.available && s.pending
}
pub fn is_available() -> bool {
    light().available
}
pub fn current_nits() -> u32 {
    light().nits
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

fn panel_wait<B: Bus>(bus: &mut B, i: u32, reg: u32) -> Result<(), Error<B::Fault>> {
    let start = bus.now_ns();
    let poll = bus.now_ns();
    let mut attempt = 0;
    loop {
        let v = if reg != 0 {
            bus.read(reg).map_err(Error::Io)?
        } else {
            0
        };
        let now = bus.now_ns();
        match idc::idc_panel_wait(
            i,
            attempt,
            v,
            now.wrapping_sub(start),
            now.wrapping_sub(poll),
        ) {
            0 => return Ok(()),
            u32::MAX => bus.relax(),
            2 => return Err(Error::Unavailable(reg)),
            _ => return Err(Error::Timeout),
        }
        attempt += 1;
    }
}

fn with_aux_a_power<B: Bus, T>(
    bus: &mut B,
    ctl: u32,
    operation: impl FnOnce(&mut B) -> Result<T, Error<B::Fault>>,
) -> Result<T, Error<B::Fault>> {
    let mut s = idc::AuxPower {
        ctl,
        dc: 0,
        pw: u32::MAX,
        status: u32::MAX,
        panel: u32::MAX,
        before: u32::MAX,
        current: u32::MAX,
    };
    let result = (|| {
        for i in 0..=13 {
            let a = idc::idc_aux_power(s, i);
            match a.op {
                idc::SKIP => (),
                idc::WRITE => bus.write(a.reg, a.value).map_err(Error::Io)?,
                idc::STABLE => power::stable(bus, a, true).map_err(|e| match e {
                    power::Error::Io(e) => Error::Io(e),
                    power::Error::Unavailable(r) => Error::Unavailable(r),
                    _ => Error::Timeout,
                })?,
                idc::WAIT | idc::DELAY => {
                    let _ = panel_wait(bus, i, a.reg);
                }
                idc::READ | idc::RAW => {
                    let read = bus.read(a.reg);
                    if i == 9 {
                        continue;
                    }
                    let value = read.map_err(Error::Io)?;
                    if a.op == idc::READ && value == u32::MAX {
                        return Err(Error::Unavailable(a.reg));
                    }
                    match i {
                        0 => s.dc = value,
                        3 => s.pw = value,
                        6 => s.status = value,
                        7 => s.panel = value,
                        11 => s.before = value,
                        _ => unreachable!(),
                    }
                }
                _ => return Err(Error::Unavailable(ctl)),
            }
        }
        operation(bus)
    })();
    for i in 14..=18 {
        let a = idc::idc_aux_power(s, i);
        match a.op {
            idc::RAW => s.current = bus.read(a.reg).unwrap_or(u32::MAX),
            idc::WRITE => {
                let _ = bus.write(a.reg, a.value);
            }
            _ => (),
        }
    }
    result
}

fn status<B: Bus>(bus: &mut B, ctl: u32, mut phase: u32) -> Result<u32, Error<B::Fault>> {
    let mut start = if phase == 0 { 0 } else { bus.now_ns() };
    let mut attempt = 0;
    loop {
        let v = bus.read(ctl).map_err(Error::Io)?;
        let elapsed = if phase == 0 {
            0
        } else {
            bus.now_ns().wrapping_sub(start)
        };
        let a = idc::idc_aux_status(phase, ctl, v, attempt, elapsed);
        match a.op {
            idc::END => return Ok(v),
            idc::WRITE => {
                bus.write(a.reg, a.value).map_err(Error::Io)?;
                return Ok(v);
            }
            idc::SKIP if phase == 0 => {
                phase = 1;
                start = bus.now_ns();
            }
            idc::SKIP => {
                bus.relax();
                attempt += 1;
            }
            _ => {
                return Err(match a.value {
                    2 => Error::Unavailable(a.extra),
                    3 => Error::Busy,
                    _ => Error::Timeout,
                });
            }
        }
    }
}

pub fn aux_a_exchange_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
    send: &[u8],
    recv: &mut [u8],
) -> Result<usize, Error<B::Fault>> {
    let mut tx = idc::Packet {
        len: send.len().try_into().map_err(|_| Error::Size)?,
        ..Default::default()
    };
    tx.bytes
        .get_mut(..send.len())
        .ok_or(Error::Size)?
        .copy_from_slice(send);
    let capacity = recv.len().try_into().map_err(|_| Error::Size)?;
    let mut rx = idc::Packet {
        len: capacity,
        ..Default::default()
    };
    let mut completion = 0;
    let mut i = 0;
    loop {
        let a = idc::idc_exchange(aux_ctl, tx, capacity, completion, i);
        match a.op {
            idc::ERROR if a.value == 4 => return Err(Error::Size),
            idc::ERROR => return Err(Error::Status(a.extra)),
            idc::WRITE => {
                if i == 0 {
                    status(bus, aux_ctl, 0)?;
                }
                bus.write(a.reg, a.value).map_err(Error::Io)?;
                if i == 5 {
                    completion = status(bus, aux_ctl, 2)?;
                }
            }
            idc::RAW => rx = idc::idc_receive(rx, i - 6, bus.read(a.reg).map_err(Error::Io)?),
            idc::END => {
                let n = a.value as usize;
                recv[..n].copy_from_slice(&rx.bytes[..n]);
                return Ok(n);
            }
            idc::SKIP => (),
            _ => return Err(Error::Size),
        }
        i += 1;
    }
}

fn dpcd<B: Bus>(bus: &mut B, ctl: u32, a: idc::Action) -> Result<u32, Error<B::Fault>> {
    let tx = idc::idc_packet(a);
    let mut rx = idc::Packet::default();
    let writing = a.op == idc::DPCD_WRITE;
    let capacity = if writing { 2 } else { a.extra as usize + 1 };
    rx.len = aux_a_exchange_at(
        bus,
        ctl,
        &tx.bytes[..tx.len as usize],
        &mut rx.bytes[..capacity],
    )? as u32;
    let fault = match idc::idc_reply(rx, a.extra, writing) {
        0 => return Ok(u32::from_le_bytes(rx.bytes[1..5].try_into().unwrap())),
        1 => ReadError::Bounds,
        3 => ReadError::Nack,
        4 => ReadError::Defer,
        _ => ReadError::InvalidReply,
    };
    Err(Error::Reply(fault))
}

fn brightness<B: Bus>(
    bus: &mut B,
    ctl: u32,
    nits: Option<u32>,
) -> Result<BacklightInfo, Error<B::Fault>> {
    let mut b = idc::Brightness {
        initial: nits.is_none(),
        nits: nits.unwrap_or_default(),
        ..Default::default()
    };
    let mut previous = None;
    let mut i = 0;
    let mut attempt = 0;
    let mut applied = None;
    let mut protocol = None;
    loop {
        let a = idc::idc_brightness(b, i);
        match a.op {
            idc::END => {
                return Ok(BacklightInfo {
                    caps: EdpBacklightCaps {
                        rev: b.caps.rev,
                        general_cap1: b.caps.general_cap1,
                        adjust_cap: b.caps.adjust_cap,
                        general_cap2: b.caps.general_cap2,
                    },
                    protocol: protocol.ok_or(Error::UnsupportedPanel)?,
                    previous_millinits: previous,
                    applied_millinits: applied.unwrap_or(a.value),
                });
            }
            idc::SKIP => (),
            idc::DPCD_READ | idc::DPCD_WRITE => {
                let mut result = dpcd(bus, ctl, a);
                if matches!(result, Err(Error::Reply(ReadError::Defer))) {
                    let retry = idc::idc_retry(i, attempt);
                    result = match panel_wait(bus, i, 0) {
                        Ok(()) if retry.op == idc::DELAY && retry.extra != u32::MAX => {
                            i = retry.extra;
                            attempt += 1;
                            continue;
                        }
                        Ok(()) => Err(Error::Timeout),
                        Err(e) => Err(e),
                    };
                }
                if i == 1 {
                    previous = result.ok();
                    b.previous = previous.unwrap_or_default();
                } else {
                    let v = result?;
                    match i {
                        0 => {
                            let [rev, general_cap1, adjust_cap, general_cap2] = v.to_le_bytes();
                            b.caps = idc::EdpBacklightCaps {
                                rev,
                                general_cap1,
                                adjust_cap,
                                general_cap2,
                            };
                        }
                        2 => b.mode = v as u8,
                        4 => {
                            protocol = Some(match a.extra {
                                3 => BacklightProtocol::LuminanceMillinits,
                                2 => BacklightProtocol::AuxPwm16,
                                _ => BacklightProtocol::AuxPwm8,
                            })
                        }
                        5 => applied = Some(v),
                        _ => (),
                    }
                }
            }
            _ => return Err(Error::UnsupportedPanel),
        }
        if i < 2 {
            attempt = 0;
        }
        i += 1;
    }
}

pub fn enforce_default_edp_backlight_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
) -> Result<BacklightInfo, Error<B::Fault>> {
    let info = with_aux_a_power(bus, aux_ctl, |bus| brightness(bus, aux_ctl, None))?;
    transition(6, info.applied_millinits);
    Ok(info)
}

pub fn set_edp_backlight_nits_at<B: Bus>(
    bus: &mut B,
    aux_ctl: u32,
    nits: u32,
) -> Result<u32, Error<B::Fault>> {
    let info = with_aux_a_power(bus, aux_ctl, |bus| brightness(bus, aux_ctl, Some(nits)))?;
    transition(6, info.applied_millinits);
    Ok(info.applied_millinits / 1000)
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
    let request = transition(3, 0);
    if !request.pending {
        return;
    }
    let target = request.nits;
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
            transition(4, applied * 1000);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: Intel eDP backlight updated nits={applied}"
            ));
        }
        Err(error) => {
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
            transition(5, code);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: Intel eDP backlight failed target={target} err={error:?}"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_input::{Event, Key, KeyState, MediaKey};
    use std::collections::VecDeque;

    const CTL: u32 = 0x16fa10;
    const POWER: u32 = 1 << 19;

    struct Panel {
        replies: VecDeque<Vec<u8>>,
        requests: Vec<Vec<u8>>,
        data: [u8; 20],
        ctl: u32,
        now: u64,
    }

    impl Panel {
        fn new(replies: &[&[u8]]) -> Self {
            Self {
                replies: replies.iter().map(|r| r.to_vec()).collect(),
                requests: vec![],
                data: [0; 20],
                ctl: 0,
                now: 0,
            }
        }
    }

    impl Bus for Panel {
        type Fault = ();
        fn read(&mut self, reg: u32) -> Result<u32, ()> {
            Ok(match reg {
                CTL => self.ctl,
                0x45404 => 1,
                0xc7200 => 1 << 31,
                0x45504 | 0xc7204 => 0,
                _ => {
                    let i = (reg - CTL - 4) as usize;
                    u32::from_be_bytes(self.data[i..i + 4].try_into().unwrap())
                }
            })
        }
        fn write(&mut self, reg: u32, value: u32) -> Result<(), ()> {
            if reg == CTL {
                if value >> 31 != 0 {
                    self.requests
                        .push(self.data[..((value >> 20) & 31) as usize].to_vec());
                    let reply = self.replies.pop_front().unwrap();
                    self.data[..reply.len()].copy_from_slice(&reply);
                    self.ctl = POWER | (1 << 30) | ((reply.len() as u32) << 20);
                } else {
                    self.ctl = value & POWER;
                }
            } else {
                let i = (reg - CTL - 4) as usize;
                self.data[i..i + 4].copy_from_slice(&value.to_be_bytes());
            }
            Ok(())
        }
        fn now_ns(&mut self) -> u64 {
            self.now += 100_000;
            self.now
        }
        fn relax(&mut self) {}
        fn publish(&mut self) {}
    }

    #[test]
    fn brightness_preserves_luminance_retries_writes_and_queues_keys() {
        assert_eq!(aux_ctl_for(0xb080), CTL);
        assert_eq!(aux_ctl_for(0x7d55), 0x64010);
        let mut bus = Panel::new(&[
            &[0, 5, 0, 0, 16],
            &[0, 0x98, 0x3a, 0],
            &[0, 0x40],
            &[0],
            &[0x20],
            &[0, 0xc2],
            &[0],
            &[0, 0x98, 0x3a, 0],
        ]);
        let info = enforce_default_edp_backlight_at(&mut bus, CTL).unwrap();
        assert_eq!(info.protocol, BacklightProtocol::LuminanceMillinits);
        assert_eq!(info.previous_millinits, Some(15_000));
        assert_eq!(info.applied_millinits, 15_000);
        assert_eq!(bus.requests[3], [0x80, 7, 0x21, 0, 0xc2]);
        assert_eq!(bus.requests[4], [0x80, 7, 0x34, 2, 0x98, 0x3a, 0]);
        assert_eq!(bus.requests[5], bus.requests[2]);
        assert_eq!(bus.requests[6], bus.requests[4]);
        assert_eq!(bus.ctl, 0);
        assert!(is_available());
        for (cap, expected) in [(6, &[0xff, 0xff][..]), (2, &[0xff][..])] {
            let mut bus = Panel::new(&[&[0, 4, 1, cap, 0], &[0, 2], &[0]]);
            assert_eq!(set_edp_backlight_nits_at(&mut bus, CTL, 1000), Ok(496));
            assert_eq!(&bus.requests[2][4..], expected);
            assert_eq!(bus.ctl, 0);
        }
        mark_available(0);
        assert_eq!((current_nits(), percent()), (5, 5));
        let generation_before = generation();
        for state in [KeyState::Pressed, KeyState::Repeat, KeyState::Released] {
            observe_event(Event::Key {
                key: Key::Media(MediaKey::BrightnessUp),
                state,
            });
        }
        assert_eq!(generation(), generation_before + 2);
        assert_eq!(transition(3, 0).nits, 30);
        assert!(!has_pending());
        request_step(false);
        transition(4, 30_000);
        assert!(has_pending());
        assert_eq!((current_nits(), percent()), (15, 10));
        assert_eq!(diagnostics(), (2, 1, 1, 0, 0));
        transition(3, 0);
    }

    #[test]
    fn failed_aux_requests_restore_power_and_bound_defer() {
        let mut bus = Panel::new(&[&[0x20][..]; 7]);
        assert_eq!(
            enforce_default_edp_backlight_at(&mut bus, CTL),
            Err(Error::Timeout)
        );
        assert_eq!(bus.requests.len(), 7);
        assert_eq!(bus.ctl, 0);
        let mut bus = Panel::new(&[&[0, 0, 1, 6, 16]]);
        assert_eq!(
            enforce_default_edp_backlight_at(&mut bus, CTL),
            Err(Error::UnsupportedPanel)
        );
        assert_eq!(bus.ctl, 0);
        assert_eq!(
            aux_a_exchange_at(&mut bus, CTL, &[], &mut [0]),
            Err(Error::Size)
        );
    }
}
