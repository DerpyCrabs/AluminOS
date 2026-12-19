//! Display well, buffer and clock leases for a single PCI owner.
#![forbid(unsafe_code)]
use super::{
    intel_display_timing::{Pipe, Timings},
    intel_guc_upload::Bus,
};
use crate::derpl_bridge::intel_display_ctrl as idc;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Readback {
        register: u32,
        expected: u32,
        observed: u32,
    },
    Io(E),
    Unavailable(u32),
    Surface,
    Clock,
    Timeout {
        register: u32,
        value: u32,
    },
    Active,
}

fn read<B: Bus>(bus: &mut B, register: u32) -> Result<u32, Error<B::Fault>> {
    let value = bus.read(register).map_err(Error::Io)?;
    if value == u32::MAX {
        return Err(Error::Unavailable(register));
    }
    Ok(value)
}

fn wait<B: Bus>(bus: &mut B, a: idc::Action) -> Result<u32, Error<B::Fault>> {
    let start = bus.now_ns();
    let mut previous = start;
    let mut attempt = 0;
    loop {
        let now = bus.now_ns();
        if now < previous {
            return Err(Error::Clock);
        }
        let value = bus.read(a.reg).map_err(Error::Io)?;
        match idc::idc_poll(a, attempt, start, previous, now, value) {
            0 => return Ok(value),
            idc::UNAVAILABLE => return Err(Error::Unavailable(a.reg)),
            idc::TIMEOUT => {
                return Err(Error::Timeout {
                    register: a.reg,
                    value,
                });
            }
            u32::MAX => bus.relax(),
            _ => return Err(Error::Clock),
        }
        previous = now;
        attempt += 1;
    }
}

pub(super) fn stable<B: Bus>(
    bus: &mut B,
    a: idc::Action,
    aux: bool,
) -> Result<(), Error<B::Fault>> {
    let mut streak = 0;
    for _ in 0..a.extra {
        streak = idc::idc_stable(streak, a.value, read(bus, a.reg)?, aux);
        match streak {
            7 => return Ok(()),
            0 => bus.write(a.reg, a.value).map_err(Error::Io)?,
            _ => (),
        }
        if aux {
            bus.relax();
        }
    }
    Err(Error::Timeout {
        register: a.reg,
        value: if aux { 0 } else { read(bus, a.reg)? },
    })
}

fn rejection<E>(code: u32) -> Error<E> {
    match code {
        idc::CLOCK | idc::CORE_CLOCK => Error::Clock,
        idc::SURFACE => Error::Surface,
        _ => Error::Active,
    }
}

/// A checked read rejects an inaccessible BAR. Raw reads also admit all ones.
pub(super) fn mmio<B: Bus>(bus: &mut B, a: idc::Action) -> Result<u32, Error<B::Fault>> {
    match a.op {
        idc::SKIP => (),
        idc::ERROR => return Err(rejection(a.value)),
        idc::READ => return read(bus, a.reg),
        idc::RAW => return bus.read(a.reg).map_err(Error::Io),
        idc::WRITE => bus.write(a.reg, a.value).map_err(Error::Io)?,
        idc::UPDATE => {
            let old = read(bus, a.reg)?;
            bus.write(a.reg, (old & !a.mask) | a.value)
                .map_err(Error::Io)?;
        }
        idc::WAIT => return wait(bus, a),
        idc::STABLE => stable(bus, a, false)?,
        idc::CHECK => {
            if read(bus, a.reg)? & a.mask != a.value {
                return Err(rejection(a.extra));
            }
        }
        idc::VERIFY => {
            bus.write(a.reg, a.value).map_err(Error::Io)?;
            let observed = read(bus, a.reg)?;
            if observed & a.mask != a.value {
                return Err(Error::Readback {
                    register: a.reg,
                    expected: a.value,
                    observed,
                });
            }
        }
        _ => return Err(Error::Active),
    }
    Ok(0)
}

fn run<B: Bus>(bus: &mut B, plan: impl Fn(u32) -> idc::Action) -> Result<(), Error<B::Fault>> {
    let mut i = 0;
    loop {
        let a = plan(i);
        if a.op == idc::END {
            return Ok(());
        }
        mmio(bus, a)?;
        i += 1;
    }
}

/// Power and CDCLK move together between register windows. Every accepted
/// transition rotates the key shared by those two handles.
#[derive(Debug)]
struct Lease(AtomicU64);
impl Lease {
    fn transition(&self, op: u32, mode: idc::Mode) -> Option<idc::Lease> {
        let lease = idc::idc_transition(self.0.load(Ordering::Acquire), op, 0, mode);
        if !lease.accepted {
            return None;
        }
        self.0.store(lease.key, Ordering::Release);
        Some(lease)
    }
}

#[derive(Debug)]
pub struct Power {
    lease: Arc<Lease>,
    #[cfg(test)]
    _device: std::sync::MutexGuard<'static, ()>,
}

// Independent mock BARs share a single hardware owner registry.
#[cfg(test)]
impl Drop for Power {
    fn drop(&mut self) {
        let current = idc::idc_inspect(self.lease.0.load(Ordering::Acquire));
        if current.phase == 1 {
            self.lease.transition(idc::RELEASE, Default::default());
        }
        if current.accepted {
            self.lease.transition(idc::FINISH, Default::default());
        }
    }
}

pub struct Dbuf(idc::Dbuf);

impl Power {
    pub fn acquire<B: Bus>(bus: &mut B) -> Result<Self, Error<B::Fault>> {
        #[cfg(test)]
        static DEVICE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        #[cfg(test)]
        let _device = DEVICE.lock().unwrap_or_else(|e| e.into_inner());

        let original = mmio(bus, idc::idc_acquire(0, 0))?;
        let dc = mmio(bus, idc::idc_acquire(1, 0))?;
        run(bus, |i| idc::idc_acquire(i + 2, dc))?;
        let lease = idc::idc_transition(0, idc::ACQUIRE, original, Default::default());
        if !lease.accepted {
            return Err(Error::Active);
        }
        Ok(Self {
            lease: Arc::new(Lease(AtomicU64::new(lease.key))),
            #[cfg(test)]
            _device,
        })
    }

    pub(super) fn transition(&self, op: u32, mode: idc::Mode) -> bool {
        self.lease.transition(op, mode).is_some()
    }

    pub(super) fn phase(&self) -> u32 {
        idc::idc_inspect(self.lease.0.load(Ordering::Acquire)).phase
    }

    pub fn program_pipe<B: Bus>(
        &self,
        bus: &mut B,
        pipe: Pipe,
        timings: Timings,
    ) -> Result<(), Error<B::Fault>> {
        run(bus, |i| idc::idc_pipe_step(timings.mode(), pipe.index(), i))
    }

    pub fn stage_primary_surface<B: Bus>(
        &self,
        bus: &mut B,
        timings: Timings,
    ) -> Result<(), Error<B::Fault>> {
        let mut mbus = 0;
        let mut i = 0;
        loop {
            let a = idc::idc_stage(timings.mode(), mbus, i);
            if a.op == idc::END {
                return Ok(());
            }
            let value = mmio(bus, a)?;
            if a.op == idc::READ {
                mbus = value;
            }
            i += 1;
        }
    }

    pub fn stage_dbuf<B: Bus>(
        &self,
        bus: &mut B,
        dual_pipe: bool,
    ) -> Result<Dbuf, Error<B::Fault>> {
        self.stage_dbuf_for(bus, dual_pipe, false)
    }

    pub fn stage_dbuf_for<B: Bus>(
        &self,
        bus: &mut B,
        dual_pipe: bool,
        display30: bool,
    ) -> Result<Dbuf, Error<B::Fault>> {
        let mut saved = idc::Dbuf {
            dual: dual_pipe,
            modern: display30,
            ..Default::default()
        };
        let mut i = 0;
        loop {
            let a = idc::idc_dbuf(saved, i, false);
            if a.op == idc::END {
                return Ok(Dbuf(saved));
            }
            let value = mmio(bus, a)?;
            match i {
                4 => saved.demand = value,
                5 => saved.mbus = value,
                6 => saved.allocation = value,
                7..=10 => saved.slices[(i - 7) as usize] = value,
                _ => (),
            }
            i += 1;
        }
    }

    pub fn retire_dbuf<B: Bus>(&self, bus: &mut B, saved: Dbuf) -> Result<(), Error<B::Fault>> {
        run(bus, |i| idc::idc_dbuf(saved.0, i, true))
    }

    pub fn release<B: Bus>(self, bus: &mut B) -> Result<(), Error<B::Fault>> {
        let lease = self
            .lease
            .transition(idc::RELEASE, Default::default())
            .ok_or(Error::Active)?;
        run(bus, |i| idc::idc_release(i, lease.mask))?;
        self.lease
            .transition(idc::FINISH, Default::default())
            .ok_or(Error::Active)?;
        Ok(())
    }
}

pub fn snapshot<B: Bus>(bus: &mut B) -> Result<[(u32, u32); 11], Error<B::Fault>> {
    let mut result = [(0, 0); 11];
    for (i, out) in result.iter_mut().enumerate() {
        let a = idc::idc_snapshot_reg(i as u32);
        *out = (a.reg, mmio(bus, a)?);
    }
    Ok(result)
}

pub fn with_core_clock<B: Bus, T>(
    bus: &mut B,
    power: &Power,
    use_clock: impl FnOnce(&mut B, &Power) -> T,
) -> Result<(u32, T), Error<B::Fault>> {
    let clock = CoreClock::acquire(bus, power)?;
    let locked = clock.locked;
    let result = use_clock(bus, power);
    clock.restore(bus)?;
    Ok((locked, result))
}

pub struct CoreClock {
    saved: idc::Clock,
    locked: u32,
    lease: Arc<Lease>,
}

impl CoreClock {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn waveform_for_pixel_clock(hz: u32) -> Option<(u32, u32)> {
        let p = idc::idc_point(hz, false);
        (p.khz != 0).then_some((p.khz, p.wave))
    }

    #[allow(dead_code)]
    pub fn xe3lpd_point_for_pixel_clock(hz: u32) -> Option<(u32, u32, u32)> {
        let p = idc::idc_point(hz, true);
        (p.khz != 0).then_some((p.ratio, p.khz, p.wave))
    }

    pub fn configure_idle_pipe<B: Bus>(&self, bus: &mut B, hz: u32) -> Result<(), Error<B::Fault>> {
        let mut current = 0;
        let mut i = 0;
        loop {
            let a = idc::idc_configure(hz, self.saved.modern, current, i);
            if a.op == idc::END {
                return Ok(());
            }
            let value = mmio(bus, a)?;
            if a.op == idc::READ {
                current = value;
            }
            i += 1;
        }
    }

    pub fn acquire<B: Bus>(bus: &mut B, power: &Power) -> Result<Self, Error<B::Fault>> {
        Self::acquire_for(bus, power, false)
    }

    pub fn acquire_for<B: Bus>(
        bus: &mut B,
        power: &Power,
        display30: bool,
    ) -> Result<Self, Error<B::Fault>> {
        let mut saved = idc::Clock {
            modern: display30,
            ..Default::default()
        };
        for i in 0..9 {
            let value = mmio(bus, idc::idc_clock_start(saved, i))?;
            match i {
                0 => saved.original = value,
                1 => saved.control = value,
                2 => saved.squash = value,
                _ => (),
            }
        }
        if !power.transition(idc::RETAIN, Default::default()) {
            return Err(Error::Active);
        }
        let mut clock = Self {
            saved,
            locked: 0,
            lease: power.lease.clone(),
        };
        let mut i = 9;
        loop {
            let a = idc::idc_clock_start(saved, i);
            if a.op == idc::END {
                return Ok(clock);
            }
            match mmio(bus, a) {
                Ok(value) if i == 12 => clock.locked = value,
                Ok(_) => (),
                Err(error) => {
                    clock.restore(bus)?;
                    return Err(error);
                }
            }
            i += 1;
        }
    }

    pub fn restore<B: Bus>(self, bus: &mut B) -> Result<(), Error<B::Fault>> {
        run(bus, |i| idc::idc_clock_restore(self.saved, i))?;
        self.lease
            .transition(idc::DROP_REF, Default::default())
            .ok_or(Error::Active)?;
        Ok(())
    }
}

#[test]
fn cdclk_holds_a_well_reference_until_restored() {
    let mut bus = super::Wells::default();
    bus.regs.insert(0x51004, 2 << 29);
    let power = Power::acquire(&mut bus).unwrap();
    let key = || power.lease.0.load(Ordering::Acquire);
    let original = key();
    let clock = CoreClock::acquire(&mut bus, &power).unwrap();
    assert!(!idc::idc_inspect(original).accepted);
    assert_eq!(idc::idc_inspect(key()).refs, 2);
    assert!(!power.transition(idc::RELEASE, Default::default()));
    clock.restore(&mut bus).unwrap();
    assert_eq!(idc::idc_inspect(key()).refs, 1);
    power.release(&mut bus).unwrap();
}
