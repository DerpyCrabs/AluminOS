#![no_std]
#![deny(unsafe_code)]
//! Pure, architecture-independent Linux x86_64 ELF64 personality contracts:
//! ELF64 parser/load planner, Linux x86_64 UAPI struct layouts & constants,
//! initial SysV stack/auxv builder, and POSIX/rootfs path resolution.

extern crate alloc;

pub mod abi;
pub mod auxv;
pub mod derpl_ffi;
pub mod elf;
mod levm_ffi;
pub mod path;
