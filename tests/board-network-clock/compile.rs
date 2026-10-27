#![no_std]
#![allow(dead_code)]
extern crate self as aluminos_network;
pub struct Config { pub address:[u8;4],pub prefix_len:u8,pub gateway:Option<[u8;4]>,pub random_seed:u64,pub connect_timeout_ms:u64 }
pub struct Endpoint {pub address:[u8;4],pub port:u16}
mod arch { #[path="../../../arch/aarch64/wall_clock.rs"] pub mod wall_clock; }
#[path="../../board/qemu-virt/network.rs"] mod arm;
pub fn read(stamp:u64,origin:u64,now:u64)->Option<(u64,u32)> {
    arm::Clock::new(stamp,origin)?.read(now)
}
