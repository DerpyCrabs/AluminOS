use crate::hv_ffi::{HvE820, hv_params, hv_parse};
use alloc::{boxed::Box, vec::Vec};

#[derive(Debug, PartialEq, Eq)]
pub enum BootError {
    Truncated,
    Magic,
    Protocol,
    Payload,
    E820,
}

#[derive(Debug)]
pub struct BzImageInfo {
    pub protocol: u16,
    pub setup_sects: u8,
    pub payload_offset: usize,
    pub init_size: Option<u32>,
    pub kernel_alignment: u32,
    pub supports_64bit_entry: bool,
    pub relocatable_kernel: bool,
    pub xloadflags: u16,
    header: Box<[u8]>,
}

pub(crate) fn check_status(code: u32) -> Result<(), BootError> {
    Err(match code {
        0 => return Ok(()),
        11 => BootError::Truncated,
        12 => BootError::Magic,
        13 => BootError::Protocol,
        14 => BootError::Payload,
        15 => BootError::E820,
        _ => unreachable!("invalid image status {code}"),
    })
}

pub fn parse_bzimage_header(image: &[u8]) -> Result<BzImageInfo, BootError> {
    parse(image, false)
}

pub(crate) fn parse(image: &[u8], strict: bool) -> Result<BzImageInfo, BootError> {
    let info = hv_parse(image, strict);
    check_status(info.status)?;
    Ok(BzImageInfo {
        protocol: info.protocol as u16,
        setup_sects: info.setup as u8,
        payload_offset: info.offset as usize,
        init_size: (info.protocol >= 0x20a).then_some(info.init as u32),
        kernel_alignment: info.alignment as u32,
        supports_64bit_entry: info.flags & 1 != 0,
        relocatable_kernel: info.relocatable,
        xloadflags: info.flags as u16,
        // hv_params rechecks the setup length and needs one payload byte.
        header: image[..=info.offset as usize].into(),
    })
}

#[derive(Clone, Copy, Debug)]
pub struct E820Entry {
    pub address: u64,
    pub size: u64,
    pub kind: u32,
}

pub fn build_boot_params(
    info: &BzImageInfo,
    cmd_line_ptr: u32,
    ramdisk_image: u32,
    ramdisk_size: u32,
    memory: &[E820Entry],
) -> Result<[u8; 4096], BootError> {
    if memory.len() > 128 {
        return Err(BootError::E820);
    }
    let regions: Vec<_> = memory
        .iter()
        .map(|r| HvE820 {
            address: r.address,
            size: r.size,
            kind: r.kind,
        })
        .collect();
    let mut page = [0; 4096];
    check_status(hv_params(
        &info.header,
        cmd_line_ptr,
        ramdisk_image,
        ramdisk_size,
        &regions,
        &mut page,
    ))?;
    Ok(page)
}
