//! Bounded MTL GMBUS EDID transactions; no GPIO fallback or Linux I2C objects.
//! Hardware sequence: Intel MIT Linux v6.18 intel_gmbus.c/intel_gmbus_regs.h.
//! Caller exclusively owns the controller and holds its display power domain.
#![forbid(unsafe_code)]
use super::intel_guc_upload::Bus;

const SELECT: u32 = 0xc5100;
const COMMAND: u32 = 0xc5104;
const STATUS: u32 = 0xc5108;
const DATA: u32 = 0xc510c;
const INTERRUPTS: u32 = 0xc5110;
const INDEX: u32 = 0xc5120;
const READY: u32 = 1 << 11;
const NACK: u32 = 1 << 10;
const ACTIVE: u32 = 1 << 9;
const WAIT: u32 = 1 << 14;
const SW_READY: u32 = 1 << 30;
const CYCLE_WAIT: u32 = 1 << 25;
const CYCLE_INDEX: u32 = 2 << 25;
const STOP: u32 = 4 << 25;
const CLEAR: u32 = 1 << 31;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> { Io(E), Pin, Block, Busy, Unavailable, Clock, Nack, Timeout(u32) }

struct Budget { start: u64, last: u64, polls: u32, ns: u64 }
impl Budget {
    fn new<B: Bus>(bus: &mut B, ns: u64) -> Self {
        let start = bus.now_ns(); Self { start, last: start, polls: 100_000, ns }
    }
    fn wait<B: Bus>(&mut self, bus: &mut B, mask: u32, value: u32, errors: bool)
        -> Result<(), Error<B::Fault>> {
        loop {
            let now = bus.now_ns();
            if now < self.last { return Err(Error::Clock); }
            self.last = now;
            let status = bus.read(STATUS).map_err(Error::Io)?;
            if status == u32::MAX { return Err(Error::Unavailable); }
            if errors && status & NACK != 0 { return Err(Error::Nack); }
            if self.polls == 0 || now - self.start >= self.ns {
                return Err(Error::Timeout(status));
            }
            self.polls -= 1;
            if status & mask == value { return Ok(()); }
            bus.relax();
        }
    }
}

/// Returns a whole block only after STOP/idle; partial reads never escape.
/// Pins must come from admitted board wiring/VBT, not connector enumeration.
/// Blocks 0..15 match the shared EDID parser's 2 KiB bound. Segment address
/// 0x30 is used only for blocks >=2, preserving older EDID devices without it.
pub fn read_block<B: Bus>(bus: &mut B, pin: u8, block: u8)
    -> Result<[u8; 128], Error<B::Fault>> {
    if !matches!(pin, 1..=5 | 9..=12) { return Err(Error::Pin); }
    if block >= 16 { return Err(Error::Block); }
    let status = bus.read(STATUS).map_err(Error::Io)?;
    if status == u32::MAX { return Err(Error::Unavailable); }
    if status & ACTIVE != 0 { return Err(Error::Busy); }
    let mut budget = Budget::new(bus, 200_000_000);
    let result = (|| {
        bus.write(INTERRUPTS, 0).map_err(Error::Io)?;
        bus.write(INDEX, 0).map_err(Error::Io)?;
        bus.write(SELECT, u32::from(pin)).map_err(Error::Io)?; // 100 kHz
        if block >= 2 {
            bus.write(DATA, u32::from(block / 2)).map_err(Error::Io)?;
            bus.write(COMMAND, SW_READY | CYCLE_WAIT | (1 << 16) | (0x30 << 1))
                .map_err(Error::Io)?;
            budget.wait(bus, WAIT, WAIT, true)?;
        }
        let offset = u32::from(block % 2) * 128;
        bus.write(COMMAND, SW_READY | CYCLE_WAIT | CYCLE_INDEX | (128 << 16)
            | (offset << 8) | (0x50 << 1) | 1).map_err(Error::Io)?;
        let mut bytes = [0; 128];
        for chunk in bytes.chunks_exact_mut(4) {
            budget.wait(bus, READY, READY, true)?;
            chunk.copy_from_slice(&bus.read(DATA).map_err(Error::Io)?.to_le_bytes());
        }
        budget.wait(bus, WAIT, WAIT, true)?;
        // STOP cannot be the first cycle. It follows the completed read.
        bus.write(COMMAND, SW_READY | STOP).map_err(Error::Io)?;
        budget.wait(bus, ACTIVE, 0, true)?;
        Ok(bytes)
    })();
    if result.is_err() {
        // Clearing NACK while active can wedge the next transaction. A failed
        // idle wait therefore leaves the error latched; caller must not retry
        // blindly or infer that controller ownership has been recovered.
        let idle = Budget::new(bus, 10_000_000).wait(bus, ACTIVE, 0, false);
        if idle.is_ok() {
            let clear = bus.write(COMMAND, CLEAR).and_then(|()| bus.write(COMMAND, 0));
            let disable = bus.write(SELECT, 0);
            clear.map_err(Error::Io)?;
            disable.map_err(Error::Io)?;
        } else {
            bus.write(SELECT, 0).map_err(Error::Io)?;
            idle?;
        }
    } else {
        bus.write(SELECT, 0).map_err(Error::Io)?;
    }
    result
}
