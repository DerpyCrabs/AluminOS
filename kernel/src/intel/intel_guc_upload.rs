//! Meteor Lake GuC firmware transfer over the already owned GT register bus.
//! Register/sequence reference: Intel MIT intel_guc_fw.c, intel_uc_fw.c,
//! intel_guc_reg.h and guc_errors_abi.h in Linux 7.3.1.
//! This is the transfer stage, not PCI ownership or complete GT initialization.
#![forbid(unsafe_code)]

use super::intel_guc_firmware::{self as firmware, Image};

pub const STATUS: u32 = 0xc000;
pub const DMA_CTRL: u32 = 0xc314;
const SHIM: u32 = 0xc064;
const SHIM2: u32 = 0xc068;
const RSA: u32 = 0xc200;
const START: u32 = 1;
const MOVE: u32 = 1 << 4;
const MAX_POLLS: usize = 1_000_000;

/// The implementation retains forcewake, reset/PCI ownership, authenticated
/// firmware backing and its pinned GGTT mappings throughout this borrow.
/// Before transfer, the owner programs WOPCM and GuC boot parameters. On error
/// it must retain all DMA backing until a separately proven device reset; this
/// interface does not free backing, reset the device or grant that proof.
pub trait Bus {
    type Fault;
    fn read(&mut self, register: u32) -> Result<u32, Self::Fault>;
    fn write(&mut self, register: u32, value: u32) -> Result<(), Self::Fault>;
    fn publish(&mut self);
    fn now_ns(&mut self) -> u64;
    fn relax(&mut self);
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Firmware(firmware::Error), Address, Busy, Clock, Timeout { register: u32, last: u32 },
    Boot { status: u32 }, Io(E),
}

/// Numeric layout only; mapping authority must be retained by the bus owner.
/// GuC RSA scratch accepts a 32-bit GGTT address. Both buffers must be pinned
/// separately and disjoint, using ordinary system memory (not the CPU BAR).
#[derive(Debug, Clone, Copy)]
pub struct Location { pub code: u64, pub signature: u64, pub wopcm_bytes: u32 }

fn admit<E>(location: Location, image: &Image) -> Result<(), Error<E>> {
    let code_end = location.code.checked_add(image.upload.len() as u64).ok_or(Error::Address)?;
    let signature_end = location.signature.checked_add(image.signature.len() as u64).ok_or(Error::Address)?;
    if location.code == 0 || location.signature == 0
        || (location.code | location.signature) & 4095 != 0
        || code_end > 1 << 32 || signature_end > 1 << 32
        || (location.code < signature_end && location.signature < code_end)
        || image.upload.len().checked_add(0x2000).is_none_or(|end| end > location.wopcm_bytes as usize) {
        return Err(Error::Address);
    }
    Ok(())
}

fn boot_failed(status: u32) -> bool {
    let bootrom = (status >> 1) & 0x7f;
    let kernel = (status >> 8) & 0xff;
    matches!(bootrom, 0x13 | 0x2b | 0x50 | 0x73 | 0x74 | 0x75 | 0x77 | 0x79 | 0x7a | 0x7e)
        || matches!(kernel, 2 | 3 | 4 | 7 | 0x60 | 0x70 | 0x71 | 0x73 | 0x74 | 0x75)
        || (status >> 30) & 3 == 1
}

fn wait<B: Bus>(bus: &mut B, register: u32, timeout_ns: u64, boot: bool) -> Result<u32, Error<B::Fault>> {
    let start = bus.now_ns();
    let mut previous = start;
    let mut last = 0;
    for _ in 0..MAX_POLLS {
        let now = bus.now_ns();
        if now < previous { return Err(Error::Clock); }
        previous = now;
        last = bus.read(register).map_err(Error::Io)?;
        if boot && boot_failed(last) { return Err(Error::Boot { status: last }); }
        // READY follows firmware authentication and initialization. Reject a
        // still-reset MIA even if stale status bits happen to contain READY.
        if if boot { last & 1 == 0 && (last >> 8) & 0xff == 0xf0 && last >> 30 == 2 } else { last & START == 0 } {
            return Ok(last);
        }
        if now - start >= timeout_ns { return Err(Error::Timeout { register, last }); }
        bus.relax();
    }
    // A stalled clock cannot create an unbounded wait.
    Err(Error::Timeout { register, last })
}

/// Firmware bytes must match the owner's authenticated, GGTT-mapped backing.
/// Returns observed GuC status, not permission to release any DMA allocation.
pub fn transfer<B: Bus>(bus: &mut B, bytes: &[u8], location: Location) -> Result<u32, Error<B::Fault>> {
    let image = firmware::inspect(bytes).map_err(Error::Firmware)?;
    admit(location, &image)?;
    if bus.read(DMA_CTRL).map_err(Error::Io)? & START != 0 { return Err(Error::Busy); }
    bus.write(SHIM, (1 << 1) | (1 << 9) | (1 << 10) | (1 << 15)).map_err(Error::Io)?;
    bus.write(0x13816c, 1).map_err(Error::Io)?; // GT doorbell enable
    let debug = bus.read(SHIM2).map_err(Error::Io)?;
    bus.write(SHIM2, debug | (1 << 11)).map_err(Error::Io)?;
    bus.write(RSA, location.signature as u32).map_err(Error::Io)?;
    bus.write(0xc300, location.code as u32).map_err(Error::Io)?;
    bus.write(0xc304, 0).map_err(Error::Io)?;
    bus.write(0xc308, 0x2000).map_err(Error::Io)?;
    bus.write(0xc30c, 7 << 16).map_err(Error::Io)?;
    bus.write(0xc310, image.upload.len() as u32).map_err(Error::Io)?;
    bus.publish();
    bus.write(DMA_CTRL, ((START | MOVE) << 16) | START | MOVE).map_err(Error::Io)?;
    let dma = wait(bus, DMA_CTRL, 100_000_000, false);
    // Clear MOVE with masked-write semantics even on a DMA timeout. This does
    // not cancel START or prove quiescence; keep the original fault if present.
    let clear = bus.write(DMA_CTRL, MOVE << 16).map_err(Error::Io);
    dma?;
    clear?;
    wait(bus, STATUS, 3_000_000_000, true)
}
