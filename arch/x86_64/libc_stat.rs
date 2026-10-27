//! Pinned mlibc ABI 7 x86-64 stat layout.
use crate::abi::Timespec;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub device: u64,
    pub inode: u64,
    pub links: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub pad: u32,
    pub special_device: u64,
    pub size: i64,
    pub block_size: i64,
    pub blocks: i64,
    pub accessed: Timespec,
    pub modified: Timespec,
    pub changed: Timespec,
    pub unused: [i64; 3],
}
const _: () = {
    assert!(core::mem::size_of::<Stat>() == 144);
    assert!(core::mem::align_of::<Stat>() == 8);
    assert!(core::mem::offset_of!(Stat, mode) == 24);
    assert!(core::mem::offset_of!(Stat, accessed) == 72);
    assert!(core::mem::offset_of!(Stat, unused) == 120);
};

pub const O_LARGEFILE: i32 = 0o100000;
pub const O_DIRECTORY: i32 = 0o200000;
pub const O_NOFOLLOW: i32 = 0o400000;
