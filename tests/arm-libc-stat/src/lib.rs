#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use aluminos_libc_native_runtime::abi::{Stat, Timespec};
    use core::mem::{align_of, offset_of, size_of};

    #[test]
    fn arm_layout_matches_pinned_c_fields() {
        assert_eq!((size_of::<Stat>(), align_of::<Stat>()), (128, 8));
        assert_eq!([offset_of!(Stat,device),offset_of!(Stat,inode),offset_of!(Stat,mode),offset_of!(Stat,links),offset_of!(Stat,uid),offset_of!(Stat,gid),offset_of!(Stat,special_device),offset_of!(Stat,pad1),offset_of!(Stat,size),offset_of!(Stat,block_size),offset_of!(Stat,pad2),offset_of!(Stat,blocks),offset_of!(Stat,accessed),offset_of!(Stat,modified),offset_of!(Stat,changed),offset_of!(Stat,unused)], [0,8,16,20,24,28,32,40,48,56,60,64,72,88,104,120]);
    }

    #[test]
    fn genuine_stat_write_preserves_adjacent_caller_canary() {
        // Matches the failing C++ frame geometry: 128 bytes supplied for stat,
        // eight bytes gap, then a saved canary. Check every adjacent byte.
        #[repr(C, align(8))]
        struct Caller { before: [u8;16], output: [u8;128], gap: [u8;8], canary: [u8;8], after: [u8;16] }
        let mut caller = Caller { before: [0x19;16], output: [0;128], gap: [0x37;8], canary: [0xa5;8], after: [0x6b;16] };
        let stat = Stat { device:1,inode:2,mode:0o100644,links:3,uid:4,gid:5,special_device:6,pad1:0,size:7,block_size:4096,pad2:0,blocks:8,accessed:Timespec {seconds:9,nanos:10},modified:Timespec {seconds:11,nanos:12},changed:Timespec {seconds:13,nanos:14},unused:[0;2] };
        // SAFETY: the actual ARM Stat is <= the independently fixed 128-byte
        // caller buffer, aligned to8; write is exclusive and no reference to
        // the temporary typed destination escapes. Guard prevents test UB on
        // a regression to the old 144-byte ABI before attempting the write.
        assert!(size_of::<Stat>() <= caller.output.len());
        assert_eq!((caller.output.as_ptr() as usize) % align_of::<Stat>(),0);
        unsafe { caller.output.as_mut_ptr().cast::<Stat>().write(stat); }
        assert_eq!(caller.before,[0x19;16]);assert_eq!(caller.gap,[0x37;8]);assert_eq!(caller.canary,[0xa5;8]);assert_eq!(caller.after,[0x6b;16]);
        assert_eq!(u32::from_le_bytes(caller.output[16..20].try_into().unwrap()),0o100644);
        assert_eq!(u32::from_le_bytes(caller.output[20..24].try_into().unwrap()),3);
        assert_eq!(i32::from_le_bytes(caller.output[56..60].try_into().unwrap()),4096);
        assert_eq!(i64::from_le_bytes(caller.output[104..112].try_into().unwrap()),13);
    }
}
