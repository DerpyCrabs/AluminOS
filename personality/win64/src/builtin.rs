use crate::derpl_ffi::pe_loader::safe::wpe_builtin;

pub const IMAGE_SIZE: u64 = 0x10000;
pub const TEXT: u64 = 0x1000;
pub const DATA: u64 = 0x8000;
pub const ENTRY_SIZE: u64 = 8;
pub const CAPACITY: u64 = (DATA - TEXT) / ENTRY_SIZE;

pub fn initialize(image: &mut [u8], base: u64) {
    assert_eq!(image.len(), IMAGE_SIZE as usize);
    assert_eq!(wpe_builtin(image, base), 0);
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
