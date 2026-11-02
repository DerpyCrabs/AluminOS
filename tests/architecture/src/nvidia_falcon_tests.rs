#[path="../../../kernel/src/nvidia_falcon.rs"]
mod falcon;
use aluminos_acpi::host::{HostError,Result};
use core::cell::Cell;
use std::collections::BTreeMap;
struct Registers { values:BTreeMap<usize,u32>, writes:Vec<(usize,u32)>, clock:Cell<u64>, stuck:bool }
impl Registers {
    fn new()->Self {Self {values:[(0x118,2)].into_iter().collect(),writes:vec![],clock:Cell::new(0),stuck:false}}
}
impl falcon::Registers for Registers {
    fn read(&mut self,o:usize)->Result<u32>{Ok(*self.values.get(&o).unwrap_or(&0))}
    fn write(&mut self,o:usize,v:u32)->Result<()> {
        self.writes.push((o,v));
        self.values.insert(o,if o==0x118 {if self.stuck {0} else {2}} else {v});Ok(())
    }
    fn now_ns(&self)->u64 {let t=self.clock.get();self.clock.set(t+10_000_000);t}
}
#[test]
fn falcon_transfer_requires_idle_before_touching_address_registers() {
    let mut r=Registers::new();r.values.insert(0x118,1);
    assert_eq!(falcon::transfer(&mut r,0x10000,false),Err(HostError::Timeout));
    assert!(r.writes.is_empty());
    let mut r=Registers::new();r.stuck=true;
    assert_eq!(falcon::transfer(&mut r,0x10000,false),Err(HostError::Timeout));
    assert_eq!(r.writes.last(),Some(&(0x118,0x600)));
}
#[test]
fn falcon_transfer_checks_full_address_extent_and_direction() {
    for address in [0,1,0x10001,1u64<<40,u64::MAX] {
        let mut r=Registers::new();
        assert_eq!(falcon::transfer(&mut r,address,false),Err(HostError::Invalid));
        assert!(r.writes.is_empty());
    }
    for (to_host,command) in [(false,0x600),(true,0x620)] {
        let mut r=Registers::new();falcon::transfer(&mut r,0x1234567800,to_host).unwrap();
        assert_eq!(r.writes,[(0x110,0x12345678),(0x128,0),(0x114,0),(0x11c,0),(0x118,command)]);
    }
}
#[test]
fn falcon_reset_waits_for_scrub_and_rejects_privilege_errors() {
    let mut r=Registers::new();r.values.insert(0xf4,1<<12);
    assert_eq!(falcon::reset(&mut r),Err(HostError::Timeout));
    assert_eq!(r.writes,[(0x3c0,1),(0x3c0,0)]);
    for value in [u32::MAX,0xbadf1000] {
        let mut r=Registers::new();r.values.insert(0x118,value);
        assert_eq!(falcon::transfer(&mut r,0x10000,false),Err(HostError::Denied));
        assert!(r.writes.is_empty());
    }
}
#[test]
fn falcon_configure_selects_physical_coherent_sysmem_preserving_other_fields() {
    let mut r=Registers::new();r.values.insert(0x600,0x10000);r.values.insert(0x624,0x10);
    falcon::configure(&mut r).unwrap();
    assert_eq!(r.values[&0x600],0x10005);assert_eq!(r.values[&0x624],0x90);
}

#[test]
fn falcon_wait_rejects_regressing_clock_and_stalled_clock_is_bounded() {
    struct Clock {samples:Cell<u64>,backwards:bool}
    impl falcon::Registers for Clock {
        fn read(&mut self,_:usize)->Result<u32>{Ok(0)}
        fn write(&mut self,_:usize,_:u32)->Result<()> {panic!("poll must not write")}
        fn now_ns(&self)->u64 {
            let n=self.samples.get();self.samples.set(n+1);
            if self.backwards {1_000_000-n} else {0}
        }
    }
    let mut r=Clock {samples:Cell::new(0),backwards:true};
    assert_eq!(falcon::wait(&mut r,0x118,2,2),Err(HostError::Internal));
    let mut r=Clock {samples:Cell::new(0),backwards:false};
    assert_eq!(falcon::wait(&mut r,0x118,2,2),Err(HostError::Timeout));
    assert_eq!(r.samples.get(),100001);
}

#[test]
fn falcon_secure_upload_keeps_virtual_code_offset_separate_from_local_offset() {
    let mut r=Registers::new();
    falcon::transfer_block(&mut r,0x120000,0x500,0x400,falcon::Transfer::SecureInstruction).unwrap();
    assert_eq!(r.writes,[(0x110,0x1200),(0x128,0),(0x114,0x400),(0x11c,0x500),(0x118,0x614)]);
    for (base,host,local) in [(0x120000,1,0),(0x120000,0,1),((1u64<<40)-256,256,0),(0x120000,0,0x1000000)] {
        let mut r=Registers::new();
        assert_eq!(falcon::transfer_block(&mut r,base,host,local,falcon::Transfer::ReadData),Err(HostError::Invalid));
        assert!(r.writes.is_empty());
    }
}
