#!/usr/bin/env python3
"""Execute owned scratch initialization before promotion with delayed CE retirement."""
from pathlib import Path
import subprocess
import tempfile

root=Path(__file__).resolve().parents[1]
source=(root/'kernel/src/nvidia/nvidia_probe.rs').read_text()
a=source.index('    fn clear_owned_physical(')
method=source[a:source.index('    fn begin_upload(',a)]
fixture=r'''
#![allow(dead_code)]
mod aluminos_acpi {pub mod host {
 #[derive(Debug)] pub enum HostError {Invalid}
 pub trait Host {fn now_ns(&self)->u64;}
}}
#[path="'''+str(root/'kernel/src/nvidia/nvidia_ce.rs')+r'''"] mod nvidia_ce;
mod nvidia_gpu_va {
 pub struct Lease {pub address:u64,pub bytes:u64}
 impl Lease {pub fn address(&self)->u64 {self.address} pub fn bytes(&self)->u64 {self.bytes}}
}
#[derive(Debug)] struct Error;
impl From<aluminos_acpi::host::HostError> for Error {fn from(_:aluminos_acpi::host::HostError)->Self {Self}}
struct Clock;
impl aluminos_acpi::host::Host for Clock {fn now_ns(&self)->u64 {1}}
struct RetainedCopy {host:Clock,failed:bool,pending:Option<u32>,serial:u32,class_engine:u32,
 registered:(u64,u64),cleared:u64,polls:usize,fail_at:Option<u64>,submissions:usize,promoted:bool}
impl RetainedCopy {
 const FENCE:u64=0x222000;
'''+method+r'''
 fn submit_words(&mut self,words:&[u32],_:u64,serial:u32,verify:bool,bytes:usize)->Result<(),Error> {
  assert!(!self.promoted);assert!(self.pending.is_none());assert!(!verify);assert_eq!(bytes,0);
  assert_eq!(words.len(),19);let physical=(u64::from(words[7])<<32)|u64::from(words[8]);
  assert_eq!(physical,self.registered.0+self.cleared);
  assert!(physical+u64::from(words[10])<=self.registered.0+self.registered.1);
  // Execute the actual encoder's method stream, retaining its existing binding.
  let mut registers=[0u32;0x710/4];let mut cursor=0;let mut launches=0;
  while cursor<words.len() {
   let header=words[cursor];cursor+=1;let first=(header&0xfff) as usize;
   let count=((header>>16)&0x1fff) as usize;assert_ne!(first,0,"no SET_OBJECT during clear or release");
   for i in 0..count {registers[first+i]=words[cursor+i];
    if (first+i)*4==0x300 {launches+=1;
     if launches==1 {assert_ne!(registers[0x300/4]&0x2000,0);assert_eq!(registers[0x700/4],0);}
     else {assert_eq!(registers[0x244/4],Self::FENCE as u32);assert_eq!(registers[0x248/4],serial);}
    }
   }
   cursor+=count;
  }
  assert_eq!(launches,2);self.pending=Some(words[10]);self.polls=0;self.submissions+=1;self.failed=false;Ok(())
 }
 fn poll_upload(&mut self)->Result<bool,Error> {
  assert!(!self.promoted);self.polls+=1;
  if self.fail_at==Some(self.cleared) {self.failed=true;return Err(Error)}
  // First observation has no fence; second has fence but nonempty FIFO.
  if self.polls<3 {return Ok(false)}
  self.cleared+=u64::from(self.pending.take().unwrap());self.serial+=1;Ok(true)
 }
 fn promote(&mut self,lease:&nvidia_gpu_va::Lease)->Result<(),Error> {
  self.clear_owned_physical(lease,1<<37)?;
  assert!(self.pending.is_none());assert_eq!(self.cleared,lease.bytes());self.promoted=true;Ok(())
 }
}
fn fresh(physical:u64,bytes:u64)->(RetainedCopy,nvidia_gpu_va::Lease) {
 (RetainedCopy {host:Clock,failed:false,pending:None,serial:0,class_engine:0x1c7b5,registered:(physical,bytes),
 cleared:0,polls:0,fail_at:None,submissions:0,promoted:false},nvidia_gpu_va::Lease {address:physical,bytes})
}
#[test] fn registered_extent_retires_fence_and_fifo_before_promotion() {
 let (mut c,l)=fresh(0x400000,3*65536);c.promote(&l).unwrap();assert!(c.promoted);assert_eq!(c.polls,3);
}
#[test] fn large_extents_split_without_overrun_or_early_reuse() {
 let bytes=nvidia_ce::SCRUB_MAX_BYTES+2*65536;let (mut c,l)=fresh(0x400000,bytes);
 c.promote(&l).unwrap();assert_eq!(c.submissions,2);assert_eq!(c.cleared,bytes);
}
#[test] fn failure_retains_pending_owned_lease_and_blocks_promotion() {
 let (mut c,l)=fresh(0x400000,nvidia_ce::SCRUB_MAX_BYTES+65536);
 c.fail_at=Some(nvidia_ce::SCRUB_MAX_BYTES);assert!(c.promote(&l).is_err());assert!(!c.promoted);
 assert!(c.failed);assert!(c.pending.is_some());assert_eq!(l.bytes(),c.registered.1);
 assert!(c.clear_owned_physical(&l,1<<37).is_err());assert_eq!(c.submissions,2);
}
#[test] fn invalid_bounds_busy_or_poisoned_channel_cannot_submit() {
 for (physical,bytes,limit) in [(0,65536,1<<37),(65536,0,1<<37),(65537,65536,1<<37),
  (65536,4096,1<<37),((1<<37)-65536,131072,1<<37),(u64::MAX-65535,65536,1<<37),(65536,65536,65536)] {
  let (mut c,l)=fresh(physical,bytes);assert!(c.clear_owned_physical(&l,limit).is_err());assert_eq!(c.submissions,0);
 }
 let (mut c,l)=fresh(65536,65536);c.pending=Some(1);assert!(c.clear_owned_physical(&l,1<<37).is_err());
 c.pending=None;c.failed=true;assert!(c.clear_owned_physical(&l,1<<37).is_err());assert_eq!(c.submissions,0);
}
'''
parent=root/'target/nvidia-scratch-clear-tests';parent.mkdir(parents=True,exist_ok=True)
work=Path(tempfile.mkdtemp(prefix='run-',dir=parent));src=work/'scratch.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024','--test',str(src),'-o',str(work/'scratch')],check=True)
subprocess.run([str(work/'scratch')],check=True)
