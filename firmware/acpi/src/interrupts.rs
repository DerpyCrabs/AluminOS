//! Numeric MADT descriptions, never mapping or interrupt-controller authority.
//! Layouts: ACPI 6.5 §5.2.12 and pinned uACPI `include/uacpi/acpi.h`.
//! Architecture consumers must validate topology, supported versions, flags,
//! resource ownership and hardware identity before touching registers.
#![forbid(unsafe_code)]

use crate::{Error, table, u32_at, u64_at};

/// GTDT GSIV and raw ACPI timer flags, not a controller binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timer { pub interrupt: u32, pub flags: u32 }

/// Fixed architectural timer fields from ACPI 6.5 §5.2.25. Platform timer
/// subtables and optional EL2 virtual timers are not interpreted by this API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gtdt {
    pub physical_el1: Timer,
    pub virtual_el1: Timer,
    pub physical_el2: Timer,
}
impl Gtdt {
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let bytes = table(bytes, b"GTDT", 96)?;
        if bytes[8] >= 3 && bytes.len() < 104 { return Err(Error::InvalidLength); }
        let timer = |offset| Timer { interrupt:u32_at(bytes,offset), flags:u32_at(bytes,offset+4) };
        Ok(Self { physical_el1:timer(56), virtual_el1:timer(64), physical_el2:timer(72) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry<'a> {
    LocalApic {
        uid: u8,
        id: u8,
        flags: u32,
    },
    IoApic {
        id: u8,
        address: u32,
        gsi_base: u32,
    },
    SourceOverride {
        bus: u8,
        source: u8,
        gsi: u32,
        flags: u16,
    },
    NmiSource {
        flags: u16,
        gsi: u32,
    },
    LocalNmi {
        uid: u8,
        flags: u16,
        lint: u8,
    },
    LocalAddressOverride {
        address: u64,
    },
    LocalX2Apic {
        uid: u32,
        id: u32,
        flags: u32,
    },
    LocalX2Nmi {
        uid: u32,
        flags: u16,
        lint: u8,
    },
    GicCpu {
        interface: u32,
        uid: u32,
        flags: u32,
        cpu_address: u64,
        redistributor: u64,
        mpidr: u64,
    },
    GicDistributor {
        id: u32,
        address: u64,
        gsi_base: u32,
        version: u8,
    },
    GicRedistributor {
        address: u64,
        length: u32,
    },
    GicIts {
        id: u32,
        address: u64,
    },
    Unknown {
        kind: u8,
        bytes: &'a [u8],
    },
}

/// A checked stream borrowing its original firmware table. No allocations or
/// architecture selection; both controller families use the same wire decoder.
pub struct Madt<'a> {
    bytes: &'a [u8],
}
impl<'a> Madt<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let bytes = table(bytes, b"APIC", 44)?;
        let mut remaining = &bytes[44..];
        while !remaining.is_empty() {
            if remaining.len() < 2 {
                return Err(Error::InvalidLength);
            }
            let length = remaining[1] as usize;
            // GICC's base through MPIDR existed before later ACPI extensions.
            // Optional performance/SPE/TRBE fields are not interpreted here.
            let minimum = match remaining[0] {
                0 => 8,
                1 => 12,
                2 => 10,
                3 => 8,
                4 => 6,
                5 => 12,
                9 => 16,
                10 => 12,
                11 => 76,
                12 => 24,
                14 => 16,
                15 => 20,
                _ => 2,
            };
            if length < minimum || length > remaining.len() {
                return Err(Error::InvalidLength);
            }
            remaining = &remaining[length..];
        }
        Ok(Self { bytes })
    }
    pub fn local_controller_address(&self) -> u32 {
        u32_at(self.bytes, 36)
    }
    pub fn flags(&self) -> u32 {
        u32_at(self.bytes, 40)
    }
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> {
        let mut remaining = &self.bytes[44..];
        core::iter::from_fn(move || {
            if remaining.is_empty() {
                return None;
            }
            let (b, rest) = remaining.split_at(remaining[1] as usize);
            remaining = rest;
            let short = |offset| u16::from_le_bytes([b[offset], b[offset + 1]]);
            Some(match b[0] {
                0 => Entry::LocalApic {
                    uid: b[2],
                    id: b[3],
                    flags: u32_at(b, 4),
                },
                1 => Entry::IoApic {
                    id: b[2],
                    address: u32_at(b, 4),
                    gsi_base: u32_at(b, 8),
                },
                2 => Entry::SourceOverride {
                    bus: b[2],
                    source: b[3],
                    gsi: u32_at(b, 4),
                    flags: short(8),
                },
                3 => Entry::NmiSource {
                    flags: short(2),
                    gsi: u32_at(b, 4),
                },
                4 => Entry::LocalNmi {
                    uid: b[2],
                    flags: short(3),
                    lint: b[5],
                },
                5 => Entry::LocalAddressOverride {
                    address: u64_at(b, 4),
                },
                9 => Entry::LocalX2Apic {
                    id: u32_at(b, 4),
                    flags: u32_at(b, 8),
                    uid: u32_at(b, 12),
                },
                10 => Entry::LocalX2Nmi {
                    flags: short(2),
                    uid: u32_at(b, 4),
                    lint: b[8],
                },
                11 => Entry::GicCpu {
                    interface: u32_at(b, 4),
                    uid: u32_at(b, 8),
                    flags: u32_at(b, 12),
                    cpu_address: u64_at(b, 32),
                    redistributor: u64_at(b, 60),
                    mpidr: u64_at(b, 68),
                },
                12 => Entry::GicDistributor {
                    id: u32_at(b, 4),
                    address: u64_at(b, 8),
                    gsi_base: u32_at(b, 16),
                    version: b[20],
                },
                14 => Entry::GicRedistributor {
                    address: u64_at(b, 4),
                    length: u32_at(b, 12),
                },
                15 => Entry::GicIts {
                    id: u32_at(b, 4),
                    address: u64_at(b, 8),
                },
                kind => Entry::Unknown { kind, bytes: b },
            })
        })
    }
}
