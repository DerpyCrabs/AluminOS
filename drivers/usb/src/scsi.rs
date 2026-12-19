//! Disk commands shared by BOT and UAS transports. Addresses and counts
//! are logical blocks; callers must not confuse them with 512-byte OS sectors.
use crate::bot::{self, Completion, Data, Status};
use crate::usbp_ffi as ffi;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Transport(crate::Error),
    Command(Sense),
    Malformed,
    Unsupported,
    Bounds,
}
pub type Result<T> = core::result::Result<T, Error>;
pub trait Commands {
    fn execute(&mut self, lun: u8, cdb: &[u8], data: Data<'_>) -> crate::Result<Completion>;
    /// BOT fetches sense separately; UAS already carries it in the status IU.
    fn sense(&mut self, lun: u8) -> Result<Sense> {
        let mut bytes = [0; 252];
        let mut cdb = [0; 16];
        let result = self
            .execute(lun, probe(3, &mut cdb)?, Data::In(&mut bytes))
            .map_err(Error::Transport)?;
        if result.status != Status::Passed || result.processed > 252 {
            return Err(Error::Malformed);
        }
        Sense::parse(&bytes[..result.processed as usize])
    }
}
pub struct BotCommands<'a, T: bot::Transport> {
    pub device: &'a mut bot::Device,
    pub transport: &'a mut T,
}
impl<T: bot::Transport> Commands for BotCommands<'_, T> {
    fn execute(&mut self, lun: u8, cdb: &[u8], data: Data<'_>) -> crate::Result<Completion> {
        self.device.execute(self.transport, lun, cdb, data)
    }
}

fn check(error: u32) -> Result<()> {
    match error {
        0 => Ok(()),
        1 => Err(Error::Bounds),
        3 => Err(Error::Unsupported),
        _ => Err(Error::Malformed),
    }
}
impl Sense {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let s = ffi::usbp_sense(bytes);
        check(s.error)?;
        Ok(Self {
            key: s.key,
            asc: s.asc,
            ascq: s.ascq,
        })
    }
}
fn probe(op: u8, cdb: &mut [u8; 16]) -> Result<&[u8]> {
    let n = ffi::usbp_probe(op, cdb);
    if n == 0 {
        return Err(Error::Malformed);
    }
    Ok(&cdb[..n])
}
fn execute<C: Commands>(c: &mut C, lun: u8, cdb: &[u8], data: Data<'_>) -> Result<u32> {
    let result = c.execute(lun, cdb, data).map_err(Error::Transport)?;
    if result.status == Status::Passed {
        return Ok(result.processed);
    }
    Err(Error::Command(c.sense(lun)?))
}

pub fn parse_luns(bytes: &[u8]) -> Result<alloc::vec::Vec<u8>> {
    let mut luns = [0; 256];
    let r = ffi::usbp_luns(bytes, &mut luns);
    check(r.error)?;
    Ok(luns[..r.count].to_vec())
}
pub fn report_luns<C: Commands>(c: &mut C) -> Result<alloc::vec::Vec<u8>> {
    let mut bytes = [0; 8 + 256 * 8];
    let mut cdb = [0; 16];
    let n = execute(c, 0, probe(0xa0, &mut cdb)?, Data::In(&mut bytes))? as usize;
    parse_luns(bytes.get(..n).ok_or(Error::Malformed)?)
}
fn exact<C: Commands>(c: &mut C, lun: u8, cdb: &[u8], data: Data<'_>, expected: u32) -> Result<()> {
    let processed = execute(c, lun, cdb, data)?;
    let receipt = ffi::UsbReceipt {
        processed,
        ..Default::default()
    };
    check(ffi::usbp_exact(receipt, expected, &[]).error)
}

fn discover_step<C: Commands>(c: &mut C, d: ffi::UsbDisk) -> Result<ffi::UsbDisk> {
    let mut cdb = [0; 16];
    let command = probe(d.op, &mut cdb)?;
    let mut bytes = [0; 36];
    let length = match d.op {
        0 | 0x35 => 0,
        0x12 => 36,
        0x25 => 8,
        0x9e => 32,
        0x1a => 4,
        _ => return Err(Error::Malformed),
    };
    let payload = &mut bytes[..length];
    let data = if payload.is_empty() {
        Data::None
    } else {
        Data::In(payload)
    };
    let next = match exact(c, d.lun, command, data, length as u32) {
        Ok(()) => ffi::usbp_discover(d, payload, false, Default::default()),
        Err(Error::Command(s)) => {
            let sense = ffi::UsbSense {
                error: 0,
                key: s.key,
                asc: s.asc,
                ascq: s.ascq,
            };
            let next = ffi::usbp_discover(d, &[], true, sense);
            if next.error == 7 {
                return Err(Error::Command(s));
            }
            next
        }
        Err(e) => return Err(e),
    };
    check(next.error)?;
    Ok(next)
}

/// Only the readiness probe may be retried after a check condition.
pub fn test_unit_ready<C: Commands>(c: &mut C, lun: u8) -> Result<()> {
    let mut d = ffi::UsbDisk {
        lun,
        op: 0,
        ..Default::default()
    };
    while d.op == 0 {
        d = discover_step(c, d)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub blocks: u64,
    pub block_bytes: u32,
}
impl Capacity {
    fn from_wire(c: ffi::UsbCapacity) -> Self {
        Self {
            blocks: c.blocks,
            block_bytes: c.block_bytes,
        }
    }
    fn wire(self) -> ffi::UsbCapacity {
        ffi::UsbCapacity {
            error: 0,
            blocks: self.blocks,
            block_bytes: self.block_bytes,
        }
    }
    pub fn read10(bytes: &[u8]) -> Result<Option<Self>> {
        let c = ffi::usbp_capacity(bytes, false);
        check(c.error)?;
        Ok((c.blocks != 0).then(|| Self::from_wire(c)))
    }
    pub fn read16(bytes: &[u8]) -> Result<Self> {
        let c = ffi::usbp_capacity(bytes, true);
        check(c.error)?;
        Ok(Self::from_wire(c))
    }
    pub fn command(self, write: bool, lba: u64, bytes: usize) -> Result<[u8; 16]> {
        let mut cdb = [0; 16];
        check(ffi::usbp_cdb(
            self.wire(),
            write,
            lba,
            bytes as u64,
            &mut cdb,
        ))?;
        Ok(cdb)
    }
}
pub struct Disk {
    pub lun: u8,
    pub capacity: Capacity,
    pub read_only: bool,
    pub supports_flush: bool,
}
impl Disk {
    pub fn discover<C: Commands>(c: &mut C, lun: u8) -> Result<Self> {
        let mut d = ffi::UsbDisk {
            lun,
            op: 0x12,
            ..Default::default()
        };
        while !d.ready {
            d = discover_step(c, d)?;
        }
        Ok(Self {
            lun,
            capacity: Capacity::from_wire(d.capacity),
            read_only: d.read_only,
            supports_flush: d.flush,
        })
    }
    fn io<C: Commands>(&self, c: &mut C, lba: u64, data: Data<'_>) -> Result<()> {
        let (op, bytes) = match &data {
            Data::In(b) => (0, b.len()),
            Data::Out(b) => (1, b.len()),
            Data::None => (2, 0),
        };
        let disk = ffi::UsbDisk {
            lun: self.lun,
            capacity: self.capacity.wire(),
            ready: true,
            read_only: self.read_only,
            flush: self.supports_flush,
            ..Default::default()
        };
        let mut cdb = [0; 16];
        let r = ffi::usbp_disk_io(disk, op, lba, bytes as u64, &mut cdb);
        check(r.error)?;
        exact(c, self.lun, &cdb[..r.count], data, bytes as u32)
    }
    pub fn read<C: Commands>(&self, c: &mut C, lba: u64, bytes: &mut [u8]) -> Result<()> {
        self.io(c, lba, Data::In(bytes))
    }
    pub fn write<C: Commands>(&self, c: &mut C, lba: u64, bytes: &[u8]) -> Result<()> {
        self.io(c, lba, Data::Out(bytes))
    }
    pub fn flush<C: Commands>(&self, c: &mut C) -> Result<()> {
        self.io(c, 0, Data::None)
    }
}
