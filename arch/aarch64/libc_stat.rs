//! Pinned mlibc ABI 7 AArch64 stat layout.
use crate::abi::Timespec;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub device: u64,
    pub inode: u64,
    pub mode: u32,
    pub links: u32,
    pub uid: u32,
    pub gid: u32,
    pub special_device: u64,
    pub pad1: u64,
    pub size: i64,
    pub block_size: i32,
    pub pad2: i32,
    pub blocks: i64,
    pub accessed: Timespec,
    pub modified: Timespec,
    pub changed: Timespec,
    pub unused: [i32; 2],
}
const _: () = {
    assert!(core::mem::size_of::<Stat>() == 128);
    assert!(core::mem::align_of::<Stat>() == 8);
    assert!(core::mem::offset_of!(Stat, mode) == 16);
    assert!(core::mem::offset_of!(Stat, accessed) == 72);
    assert!(core::mem::offset_of!(Stat, unused) == 120);
};

pub const O_LARGEFILE: i32 = 0o400000;
pub const O_DIRECTORY: i32 = 0o40000;
pub const O_NOFOLLOW: i32 = 0o100000;
