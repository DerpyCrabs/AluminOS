//! Direct 64-bit Linux boot into contiguous RAM below 4 GiB.
use crate::guest_memory::{GuestMemory, MemoryError};
use crate::hv_ffi::{HvBoot, hv_boot, hv_boot_step};
use crate::linux_boot::{self, BootError, BzImageInfo};

pub const CMDLINE: &str = "console=ttyS0,115200n8 earlycon=uart,io,0x3f8,115200n8 nokaslr";
pub const ZERO_PAGE: u64 = 0x7000;
pub const COMMAND_LINE: u64 = 0x20000;
pub const PML4: u64 = 0x10000;
pub const GDT: u64 = 0x6000;

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    Header(BootError),
    Layout,
    CommandLine,
    Memory(MemoryError),
}
impl From<MemoryError> for LoadError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}
pub fn parse_bzimage_header(image: &[u8]) -> Result<BzImageInfo, BootError> {
    linux_boot::parse(image, true)
}

fn check_status(code: u32) -> Result<(), LoadError> {
    match code {
        16 => Err(LoadError::Layout),
        17 => Err(LoadError::CommandLine),
        _ => linux_boot::check_status(code).map_err(LoadError::Header),
    }
}

#[derive(Debug)]
pub struct EntryState {
    pub rip: u64,
    pub rsi: u64,
    pub rsp: u64,
    pub rflags: u64,
    pub cr0: u64,
    pub cr3: u64,
    pub cr4: u64,
    pub efer: u64,
    pub gdtr_base: u64,
    pub gdtr_limit: u16,
    pub cs: u16,
    pub ds: u16,
    pub es: u16,
    pub ss: u16,
}
/// Load into fresh, zeroed RAM. initrd is (guest physical address, contents).
/// Discard the candidate RAM if its backing store fails during a write.
pub fn load_linux<M: GuestMemory + ?Sized>(
    ram: &mut M,
    ram_size: u64,
    image: &[u8],
    load_addr: u32,
    cmdline: &str,
    initrd: Option<(u32, &[u8])>,
) -> Result<EntryState, LoadError> {
    let (rd, data) = initrd.unwrap_or((0, &[]));
    let config = HvBoot {
        ram: ram_size,
        base: load_addr,
        rd,
        rd_len: data.len() as u64,
    };
    let cmd = cmdline.as_bytes();
    let entry = hv_boot(config, image, cmd);
    check_status(entry.status)?;
    let mut page = [0; 4096];
    for seq in 0.. {
        let step = hv_boot_step(config, image, cmd, seq, &mut page);
        check_status(step.status)?;
        let src = match step.source {
            0 => break,
            1 => {
                ram.check(step.address, step.length, true)?;
                continue;
            }
            2 => &page[..],
            3 => cmd,
            4 => image,
            5 => data,
            _ => return Err(LoadError::Layout),
        };
        let start = step.offset as usize;
        ram.write(step.address, &src[start..start + step.length as usize])?;
    }
    Ok(EntryState {
        rip: entry.rip,
        rsi: entry.rsi,
        rsp: entry.rsp,
        rflags: entry.rflags,
        cr0: entry.cr0,
        cr3: entry.cr3,
        cr4: entry.cr4,
        efer: entry.efer,
        gdtr_base: entry.gdtr_base,
        gdtr_limit: entry.gdtr_limit,
        cs: entry.cs,
        ds: entry.ds,
        es: entry.es,
        ss: entry.ss,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_command_line_matches_core() {
        let mut bytes = [0; super::CMDLINE.len()];
        assert_eq!(crate::hv_ffi::hv_cmdline(&mut bytes), bytes.len());
        assert_eq!(bytes, super::CMDLINE.as_bytes());
    }
}
