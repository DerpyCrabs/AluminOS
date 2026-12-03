//! Polling-oriented legacy devices. PIT time is supplied by the VMM in 1193182 Hz ticks.
use crate::uart::{COM1, Uart16550};
#[derive(Clone, Copy)]
pub enum Width {
    Byte = 1,
    Word = 2,
    Dword = 4,
}
#[derive(Default)]
pub struct IoBus {
    pub uart: Uart16550,
    pub shutdown_requested: bool,
    pub reset_requested: bool,
    pic_mask: [u8; 2],
    pic_init: [u8; 2],
    pci_addr: u32,
    rtc_index: u8,
    rtc: [u8; 16],
    pit_reload: u16,
    pit_mode: u8,
    pit_low: u8,
    pit_write_high: bool,
    pit_read_high: bool,
    pit_latch: Option<u16>,
    pit_elapsed: u32,
    pm_timer: u32,
    pm_enable: [u8; 2],
}
impl IoBus {
    pub fn advance_pit(&mut self, ticks: u32) {
        self.pm_timer = self.pm_timer.wrapping_add(ticks.wrapping_mul(3)) & 0x00ff_ffff;
        let period = if self.pit_reload == 0 {
            65536
        } else {
            u32::from(self.pit_reload)
        };
        self.pit_elapsed =
            ((u64::from(self.pit_elapsed) + u64::from(ticks)) % u64::from(period)) as u32;
    }
    fn counter(&self) -> u16 {
        self.pit_reload.wrapping_sub(self.pit_elapsed as u16)
    }
    fn read_byte(&mut self, p: u16) -> u8 {
        match p {
            COM1..=0x3ff => self.uart.read((p - COM1) as u8),
            0x20 | 0xa0 | 0x80 => 0,
            0x21 | 0xa1 => self.pic_mask[usize::from(p > 0x80)],
            0x40 => {
                let count = self.pit_latch.unwrap_or_else(|| self.counter());
                let high = self.pit_mode == 2 || self.pit_mode == 3 && self.pit_read_high;
                if self.pit_mode == 3 {
                    self.pit_read_high = !self.pit_read_high
                }
                if !self.pit_read_high {
                    self.pit_latch = None
                }
                (if high { count >> 8 } else { count }) as u8
            }
            0x41..=0x43 => 0,
            0x70 => self.rtc_index,
            0x71 => match self.rtc_index & 127 {
                7 | 8 => 1,
                9 => 0x24,
                0xd => 0x80,
                i => self.rtc.get(i as usize).copied().unwrap_or(0),
            },
            0x600 | 0x601 | 0x605 => 0,
            0x602..=0x603 => self.pm_enable[(p - 0x602) as usize],
            0x604 => 1, // SCI_EN: firmware starts in ACPI mode.
            0x608..=0x60b => self.pm_timer.to_le_bytes()[(p - 0x608) as usize],
            0xcf8..=0xcfb => self.pci_addr.to_le_bytes()[(p - 0xcf8) as usize],
            _ => 255,
        }
    }
    pub fn read(&mut self, port: u16, width: Width) -> u32 {
        let mut b = [0; 4];
        for (i, v) in b[..width as usize].iter_mut().enumerate() {
            *v = self.read_byte(port.wrapping_add(i as u16));
        }
        u32::from_le_bytes(b)
    }
    pub fn write(&mut self, port: u16, width: Width, value: u32) {
        // CF9 overlaps the PCI configuration-address dword at CF8.
        match (port, width) {
            (0x604, Width::Word | Width::Dword) if value & 0x3c00 == 0x2000 => {
                self.shutdown_requested = true;
                return;
            }
            (0x64, Width::Byte) if value as u8 == 0xfe => self.reset_requested = true,
            (0xcf9, Width::Byte) => {
                self.reset_requested |= value & 4 != 0;
                return;
            }
            _ => {}
        }
        for (i, &v) in value.to_le_bytes()[..width as usize].iter().enumerate() {
            let p = port.wrapping_add(i as u16);
            match p {
                COM1..=0x3ff => self.uart.write((p - COM1) as u8, v),
                0x20 | 0xa0 if v & 0x10 != 0 => {
                    self.pic_init[usize::from(p > 0x80)] = if v & 1 != 0 { 3 } else { 2 }
                }
                0x21 | 0xa1 => {
                    let i = usize::from(p > 0x80);
                    if self.pic_init[i] > 0 {
                        self.pic_init[i] -= 1
                    } else {
                        self.pic_mask[i] = v
                    }
                }
                0x43 if v >> 6 == 0 => {
                    let mode = (v >> 4) & 3;
                    if mode == 0 {
                        if self.pit_latch.is_none() {
                            self.pit_latch = Some(self.counter())
                        }
                    } else {
                        self.pit_mode = mode;
                        self.pit_write_high = false;
                        self.pit_read_high = false;
                        self.pit_latch = None;
                    }
                }
                0x40 => {
                    if self.pit_mode == 3 && !self.pit_write_high {
                        self.pit_low = v;
                        self.pit_write_high = true;
                    } else {
                        self.pit_reload = match self.pit_mode {
                            2 => u16::from(v) << 8,
                            3 => u16::from_le_bytes([self.pit_low, v]),
                            _ => u16::from(v),
                        };
                        self.pit_elapsed = 0;
                        self.pit_write_high = false;
                    }
                }
                0x70 => self.rtc_index = v,
                0x71 => {
                    if let Some(slot) = self.rtc.get_mut((self.rtc_index & 127) as usize) {
                        *slot = v;
                    }
                }
                0x602..=0x603 => self.pm_enable[(p - 0x602) as usize] = v,
                0xcf8..=0xcfb => {
                    let shift = (p - 0xcf8) * 8;
                    self.pci_addr = self.pci_addr & !(255 << shift) | u32::from(v) << shift;
                }
                _ => {}
            }
        }
    }
}

use alloc::collections::BTreeMap;
/// Shadow state only. Unknown MSRs return None/false for guest #GP injection.
/// KVM paravirtual features and APIC timer delivery must stay hidden in CPUID.
#[derive(Default)]
pub struct MsrState {
    values: BTreeMap<u32, u64>,
}
impl MsrState {
    pub fn read(&self, id: u32) -> Option<u64> {
        let reset = match id {
            0x1b => 0xfee00900,
            0x1a0 => 1,
            0xfe => 0x508,
            0x277 => 0x0007040600070406,
            0xc0000080 => 0x500,
            0x803 => 0x50014,
            0x200..=0x20f
            | 0x250
            | 0x258..=0x259
            | 0x268..=0x26f
            | 0x2ff
            | 0x800..=0x83f
            | 0x4b564d00..=0x4b564d08
            | 0x11..=0x12 => 0,
            _ => return None,
        };
        Some(self.values.get(&id).copied().unwrap_or(reset))
    }
    pub fn write(&mut self, id: u32, value: u64) -> bool {
        if self.read(id).is_none() || matches!(id, 0xfe | 0x802 | 0x803) {
            return false;
        }
        if !matches!(id,0x80b|0x4b564d00..=0x4b564d08|0x11..=0x12) {
            self.values.insert(id, value);
        }
        true
    }
}
