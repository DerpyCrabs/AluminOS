//! Exercises the native PCI transaction after its reviewed workspace integration.
extern crate alloc;
mod derpl_bridge {
    include!(concat!(env!("OUT_DIR"), "/pci_bus_bridge.rs"));
}
#[path = "../../kernel/src/pci_device.rs"]
mod pci_device;
use aluminos_acpi::host::{HostError, Result};
use pci_device::{Configuration, admit_bus_master};
struct Config {
    bytes: [u8; 256],
    writes: Vec<(usize, bool, u32)>,
    ignore: bool,
}
impl Config {
    fn new() -> Self {
        let mut s = Self {
            bytes: [0; 256],
            writes: Vec::new(),
            ignore: false,
        };
        s.bytes[4] = 2;
        s
    }
}
impl Configuration for Config {
    fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
        let n = if short { 2 } else { 4 };
        let mut bytes = [0; 4];
        bytes[..n].copy_from_slice(&self.bytes[offset..offset + n]);
        Ok(u32::from_le_bytes(bytes))
    }
    fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
        self.writes.push((offset, short, value));
        let n = if short { 2 } else { 4 };
        if !self.ignore {
            self.bytes[offset..offset + n].copy_from_slice(&value.to_le_bytes()[..n]);
        }
        Ok(())
    }
}
#[test]
fn bus_master_requires_real_command_readback() {
    let mut c = Config::new();
    admit_bus_master(&mut c).unwrap();
    assert_eq!(c.read(4, true), Ok(0x406));
    assert_eq!(c.writes, [(4, true, 0x406)]);
    let mut c = Config::new();
    c.ignore = true;
    assert_eq!(admit_bus_master(&mut c), Err(HostError::Mapping));
}
#[test]
fn enabled_dma_decode_or_interrupts_are_rejected_before_write() {
    for command in [0, 1, 3, 6] {
        let mut c = Config::new();
        c.bytes[4] = command;
        assert_eq!(admit_bus_master(&mut c), Err(HostError::Denied));
        assert!(c.writes.is_empty());
    }
    for (kind, control) in [(5, 1u16), (0x11, 0x8000)] {
        let mut c = Config::new();
        c.bytes[6] = 0x10;
        c.bytes[0x34] = 0x40;
        c.bytes[0x40] = kind;
        c.bytes[0x42..0x44].copy_from_slice(&control.to_le_bytes());
        assert_eq!(admit_bus_master(&mut c), Err(HostError::Denied));
        assert!(c.writes.is_empty());
    }
}
#[test]
fn cyclic_capability_list_fails_finitely() {
    let mut c = Config::new();
    c.bytes[6] = 0x10;
    c.bytes[0x34] = 0x40;
    c.bytes[0x41] = 0x40;
    assert_eq!(admit_bus_master(&mut c), Err(HostError::Invalid));
    assert!(c.writes.is_empty());
}
