#![no_std]
#![forbid(unsafe_code)]
//! Pure, architecture-independent Linux x86_64 ELF64 personality contracts:
//! ELF64 parser/load planner, Linux x86_64 UAPI struct layouts & constants,
//! initial SysV stack/auxv builder, and POSIX/rootfs path resolution.

extern crate alloc;

pub mod abi;
pub mod auxv;
pub mod elf;
pub mod path;
