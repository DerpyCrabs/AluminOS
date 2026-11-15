//! Private mlibc ABI 7 data, selected for the target architecture. Checked by abi/target.c against the pinned
//! generated target sysroot; never against the Spark host's libc.
use crate::native::*;
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub seconds: i64,
    pub nanos: i64,
}
include!(concat!(env!("OUT_DIR"), "/stat.rs"));
pub use stat::{Stat, O_LARGEFILE, O_DIRECTORY, O_NOFOLLOW};
/// Positive errors; caller's libc wrapper sets errno.
pub fn errno(error: Error) -> i32 {
    match error {
        Error::Invalid => 22,
        Error::Missing => 2,
        Error::Denied => 13,
        Error::NotOwner => 1,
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
        Error::NoSpace => 28,
        Error::DirectoryNotEmpty => 39,
        Error::TooManyLinks => 31,
        Error::SymlinkLoop => 40,
    }
}
pub const O_CLOEXEC: i32 = 0o2000000;
#[derive(Debug, PartialEq, Eq)]
pub struct Open {
    pub native: OpenOptions,
    pub append: bool,
    pub close_on_exec: bool,
}
pub fn creation_permissions(mode: u32) -> Result<CreationPermissions> {
    // Special inode flags require explicit policy support; never discard them.
    if mode & !0o777 != 0 { return Err(Error::Unsupported); }
    let grants=|bits:u32|Permissions{read:bits&4!=0,write:bits&2!=0,execute:bits&1!=0};
    Ok(CreationPermissions{owner:grants(mode>>6),group:grants(mode>>3),other:grants(mode)})
}
pub fn open(flags: i32, mode: u32) -> Result<Open> {
    const ALLOWED: i32 = 3 | 0o100 | 0o200 | 0o1000 | 0o2000 | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_LARGEFILE;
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
    let permissions = creation_permissions(if create { mode } else { 0 })?;
    Ok(Open {
        native: OpenOptions {
            access,
            create,
            exclusive,
            truncate,
            directory: flags & O_DIRECTORY != 0,
            follow_links: flags & O_NOFOLLOW == 0,
            permissions,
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
        // Native monotonic time uses the admitted immutable counter frequency;
        // it is not slewed by wall-clock/NTP adjustments. RAW reads therefore
        // share that clock. This decoder is only used by clock_gettime.
        1 | 4 => Ok(Clock::Monotonic),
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
opaque!(Sockaddr, Msghdr, Pollfd, Sigset, Termios, Rusage, Rlimit, Statvfs);

#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Flock { pub kind:i16,pub whence:i16,pub start:i64,pub length:i64,pub pid:i32 }
/// Normalize negative-length POSIX ranges with checked signed offsets.
pub fn lock_range(base:u64,start:i64,length:i64)->Result<(u64,u64)>{
    let anchor=i128::from(base)+i128::from(start);
    let first=anchor+i128::from(length.min(0));
    let last=if length==0{i128::from(i64::MAX)}else{anchor+i128::from(length.max(0))-1};
    if first<0 || anchor<0{return Err(Error::Invalid)}
    if anchor>i128::from(i64::MAX) || first>i128::from(i64::MAX) || last>i128::from(i64::MAX){return Err(Error::Overflow)}
    Ok((first as u64,if length==0{0}else{length.unsigned_abs()}))
}
