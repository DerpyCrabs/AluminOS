//! Layout of a mapped PE32+ module backed by native Win64 functions.
//! Each entry is a tail jump. Its target lives in a separate, non-executable
//! section, so resolving another import never requires writable code.
pub const IMAGE_SIZE: u64 = 0x10000;
pub const TEXT: u64 = 0x1000;
pub const DATA: u64 = 0x8000;
pub const ENTRY_SIZE: u64 = 8;
pub const CAPACITY: u64 = (DATA - TEXT) / ENTRY_SIZE;

pub fn initialize(image: &mut [u8], base: u64) {
    assert_eq!(image.len(), IMAGE_SIZE as usize);
    image.fill(0);
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    image[0x80..0x84].copy_from_slice(b"PE\0\0");
    for (offset, value) in [
        (0x84, 0x8664u16),
        (0x86, 2),
        (0x94, 0xf0),
        (0x96, 0x2022),
        (0x98, 0x20b),
        (0xdc, 3),
    ] {
        image[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    image[0xb0..0xb8].copy_from_slice(&base.to_le_bytes());
    for (offset, value) in [
        (0x9c, DATA - TEXT),
        (0xa0, IMAGE_SIZE - DATA),
        (0xac, TEXT),
        (0xb8, TEXT),
        (0xbc, 0x200),
        (0xd0, IMAGE_SIZE),
        (0xd4, 0x200),
        (0x104, 16),
    ] {
        image[offset..offset + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
    for (offset, name, start, end, flags) in [
        (0x188, b".text", TEXT, DATA, 0x60000020u32),
        (0x1b0, b".data", DATA, IMAGE_SIZE, 0xc0000040),
    ] {
        let section = &mut image[offset..offset + 40];
        section[..5].copy_from_slice(name);
        let size = ((end - start) as u32).to_le_bytes();
        let rva = (start as u32).to_le_bytes();
        section[8..12].copy_from_slice(&size);
        section[12..16].copy_from_slice(&rva);
        section[16..20].copy_from_slice(&size);
        section[20..24].copy_from_slice(&rva);
        section[36..40].copy_from_slice(&flags.to_le_bytes());
    }
    // AMD64 jmp qword ptr [rip + disp32], followed by two padding bytes.
    let displacement = ((DATA - TEXT - 6) as i32).to_le_bytes();
    for entry in image[TEXT as usize..DATA as usize].chunks_exact_mut(ENTRY_SIZE as usize) {
        entry[..2].copy_from_slice(&[0xff, 0x25]);
        entry[2..6].copy_from_slice(&displacement);
        entry[6..].fill(0xcc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::PeImage;

    #[test]
    fn builtin_entries_reference_distinct_aligned_non_executable_slots() {
        let mut bytes = alloc::vec![0xff; IMAGE_SIZE as usize];
        initialize(&mut bytes, 0x100000000);
        let pe = PeImage::parse(&bytes).unwrap();
        assert_eq!(pe.sections.len(), 2);
        assert_eq!(pe.size_of_image as u64, IMAGE_SIZE);
        for i in 0..CAPACITY {
            let code = (TEXT + i * ENTRY_SIZE) as usize;
            assert_eq!(&bytes[code..code + 2], &[0xff, 0x25]);
            let disp = i32::from_le_bytes(bytes[code + 2..code + 6].try_into().unwrap());
            let slot = (code + 6).checked_add_signed(disp as isize).unwrap();
            assert_eq!(slot as u64, DATA + i * ENTRY_SIZE);
            assert_eq!(&bytes[slot..slot + 8], &[0; 8]);
        }
    }
}
