//! Private mlibc ABI 7 x86-64 data. Checked by abi/target.c against the pinned
//! generated target sysroot; never against the Spark host's libc.
use crate::native::*;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub seconds: i64,
    pub nanos: i64,
}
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
/// Positive errors; caller's libc wrapper sets errno.
pub fn errno(error: Error) -> i32 {
    match error {
        Error::Invalid => 22,
        Error::Missing => 2,
        Error::Denied => 13,
        Error::Exhausted => 12,
        Error::HandleLimit => 24,
        Error::Busy => 16,
        Error::Interrupted => 4,
        Error::TimedOut => 110,
        Error::CompareMismatch => 11,
        Error::NotDirectory => 20,
        Error::IsDirectory => 21,
        Error::ReadOnly => 30,
        Error::AlreadyExists => 17,
        Error::NotSeekable => 29,
        Error::NotTerminal => 25,
        Error::NameTooLong => 36,
        Error::Overflow => 75,
        Error::Io => 5,
        Error::Unsupported => 95,
        Error::BadHandle => 9,
    }
}
pub const O_CLOEXEC: i32 = 0o2000000;
// Pinned x86 mlibc flag; native offsets/cursors are already 64-bit.
pub const O_LARGEFILE: i32 = 0o100000;
#[derive(Debug, PartialEq, Eq)]
pub struct Open {
    pub native: OpenOptions,
    pub append: bool,
    pub close_on_exec: bool,
}
pub fn open(flags: i32, mode: u32) -> Result<Open> {
    const ALLOWED: i32 = 3 | 0o100 | 0o200 | 0o1000 | 0o2000 | 0o200000 | 0o400000 | O_CLOEXEC | O_LARGEFILE;
    if flags & !ALLOWED != 0 {
        return Err(Error::Unsupported);
    }
    let access = match flags & 3 {
        0 => Access::Read,
        1 => Access::Write,
        2 => Access::ReadWrite,
        _ => return Err(Error::Invalid),
    };
    let create = flags & 0o100 != 0;
    let exclusive = flags & 0o200 != 0;
    let truncate = flags & 0o1000 != 0;
    if (exclusive && !create) || (truncate && !access.writable()) {
        return Err(Error::Invalid);
    }
    // This stage has no uid/gid/access-policy mapping. Do not silently discard it.
    if create && mode & !0o700 != 0 {
        return Err(Error::Unsupported);
    }
    Ok(Open {
        native: OpenOptions {
            access,
            create,
            exclusive,
            truncate,
            directory: flags & 0o200000 != 0,
            follow_links: flags & 0o400000 == 0,
            permissions: Permissions {
                read: create && mode & 0o400 != 0,
                write: create && mode & 0o200 != 0,
                execute: create && mode & 0o100 != 0,
            },
        },
        append: flags & 0o2000 != 0,
        close_on_exec: flags & O_CLOEXEC != 0,
    })
}
pub fn timeout(value: Timespec) -> Result<Duration> {
    if value.seconds < 0 || !(0..1_000_000_000).contains(&value.nanos) {
        return Err(Error::Invalid);
    }
    Ok(Duration {
        seconds: value.seconds as u64,
        nanos: value.nanos as u32,
    })
}
pub fn clock(id: i32) -> Result<Clock> {
    match id {
        0 => Ok(Clock::Wall),
        1 => Ok(Clock::Monotonic),
        _ => Err(Error::Invalid),
    }
}
pub fn dup_flags(flags: i32) -> Result<bool> {
    match flags {
        0 => Ok(false),
        O_CLOEXEC => Ok(true),
        _ => Err(Error::Invalid),
    }
}
// Pointer-only opaque argument types for explicitly unavailable capabilities.
// No layouts are guessed and no such object is dereferenced in this personality.
macro_rules! opaque { ($($name:ident),*) => {$(#[repr(C)] pub struct $name { _private: [u8;0] })*}; }
opaque!(Sockaddr, Msghdr, Pollfd, Sigset, Termios, Rusage, Rlimit);
