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
    header: [u8; 128],
}

pub fn parse_bzimage_header(image: &[u8]) -> Result<BzImageInfo, BootError> {
    let field = |at: usize, n: usize| image.get(at..at + n).ok_or(BootError::Truncated);
    let word = |at| Ok::<_, BootError>(u16::from_le_bytes(field(at, 2)?.try_into().unwrap()));
    let dword = |at| Ok::<_, BootError>(u32::from_le_bytes(field(at, 4)?.try_into().unwrap()));
    if word(0x1fe)? != 0xaa55 || field(0x202, 4)? != b"HdrS" {
        return Err(BootError::Magic);
    }
    let protocol = word(0x206)?;
    if protocol < 0x206 {
        return Err(BootError::Protocol);
    }
    let setup_sects = match image[0x1f1] {
        0 => 4,
        n => n,
    };
    let payload_offset = (usize::from(setup_sects) + 1) * 512;
    let kernel_alignment = dword(0x230)?;
    let init_size = if protocol >= 0x20a {
        Some(dword(0x260)?)
    } else {
        None
    };
    let supports_64bit_entry = protocol >= 0x20c && word(0x236)? & 1 != 0;
    if payload_offset >= image.len() {
        return Err(BootError::Payload);
    }
    // The short jump at 0x200 marks the end of the image's setup header.
    let mut header = [0; 128];
    let end = (0x202 + usize::from(image[0x201])).min(0x1f1 + header.len());
    header[..end - 0x1f1].copy_from_slice(field(0x1f1, end - 0x1f1)?);
    Ok(BzImageInfo {
        protocol,
        setup_sects,
        payload_offset,
        init_size,
        kernel_alignment,
        supports_64bit_entry,
        relocatable_kernel: image[0x234] != 0,
        xloadflags: if protocol >= 0x20c { word(0x236)? } else { 0 },
        header,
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
    let mut page = [0; 4096];
    page[0x1f1..0x1f1 + info.header.len()].copy_from_slice(&info.header);
    page[0x210] = 0xff;
    // Preserve the image's loadflags while disabling the real-mode heap.
    page[0x211] &= !0x80;
    for (offset, value) in [
        (0x218, ramdisk_image),
        (0x21c, ramdisk_size),
        (0x228, cmd_line_ptr),
    ] {
        page[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    page[0x1e8] = memory.len() as u8;
    for (slot, entry) in page[0x2d0..].chunks_exact_mut(20).zip(memory) {
        if entry.address.checked_add(entry.size).is_none() {
            return Err(BootError::E820);
        }
        slot[..8].copy_from_slice(&entry.address.to_le_bytes());
        slot[8..16].copy_from_slice(&entry.size.to_le_bytes());
        slot[16..].copy_from_slice(&entry.kind.to_le_bytes());
    }
    Ok(page)
}
