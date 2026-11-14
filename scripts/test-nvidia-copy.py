#!/usr/bin/env python3
"""Execute actual CE staging/completion methods against controlled DMA ports."""
from pathlib import Path
import subprocess
import tempfile

root=Path(__file__).resolve().parents[1]
source=(root/'kernel/src/nvidia_probe.rs').read_text()
stage=source[source.index('    fn stage<T>'):source.index('    fn initialize_scanouts')]
poll=source[source.index('    fn poll_upload'):source.index('/// Retained firmware queue ownership')]
pending=source[source.index('struct PendingCopy {'):source.index('#[cfg(not(test))]\nimpl RetainedCopy {')]
fixture=r'''
#![allow(dead_code)]
use std::cell::Cell;
mod aluminos_acpi {pub mod host {
 #[derive(Debug)] pub enum HostError {Denied,Invalid,Internal}
 pub trait Host {fn now_ns(&self)->u64;}
}}
mod aluminos_display {#[derive(Debug,PartialEq)] pub enum Error {Device,InvalidFrame}}
#[path="'''+str(root/'kernel/src/nvidia_ce.rs')+r'''"] mod nvidia_ce;
#[derive(Debug)] struct Error;
impl From<aluminos_acpi::host::HostError> for Error {fn from(_:aluminos_acpi::host::HostError)->Self{Self}}
struct Host(Cell<u64>);
impl aluminos_acpi::host::Host for Host {fn now_ns(&self)->u64{self.0.get()}}
struct Buffer(Vec<u8>);
impl Buffer {
 unsafe fn reclaim_quiesced(self)->Self{self}
 fn publish(self)->Self{self}
 fn as_bytes(&self)->&[u8]{&self.0}
 fn as_bytes_mut(&mut self)->&mut [u8]{&mut self.0}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct Surface {bytes:usize,pitch:u32,height:u32}
mod nvidia_display {pub use super::Surface;}
struct Irq {calls:u32,fail:bool}
impl Irq {fn acknowledge(&mut self,_:())->Result<(),Error>{self.calls+=1;if self.fail {Err(Error)}else{Ok(())}}}
struct RetainedCopy {
 device:(),irq:Irq,
 host:Host,commands:u32,get:u32,failed:bool,pending:Option<PendingCopy>,
 data:Option<Buffer>,readback:Option<Buffer>,surface:Surface,scanouts:Vec<(Surface,(u64,u64),u64)>,
 verified:u32,timings:[u64;4],total_ns:u64,max_ns:u64,put:u32,serial:u32,
}
fn read_display_notifier(value:&u32,offset:usize)->Result<u32,Error>{assert_eq!(offset,8192);Ok(*value)}
'''+pending+r'''
impl RetainedCopy {
 fn userd(&self,offset:usize,write:Option<u32>)->Result<u32,Error>{assert_eq!(offset,0x88);assert!(write.is_none());Ok(self.get)}
'''+stage+poll+r'''
fn fresh(verify:bool)->RetainedCopy {
 RetainedCopy {device:(),irq:Irq{calls:0,fail:false},host:Host(Cell::new(20)),commands:0,get:511,failed:false,
  pending:Some(PendingCopy {start:5,submitted:10,fenced:None,next:0,serial:2,verify,bytes:4,
   completion:nvidia_ce::ValueCompletion::new(2,10,100,4)}),
  data:Some(Buffer(vec![1;4])),readback:Some(Buffer(vec![1;4])),surface:Surface{bytes:4,pitch:4,height:1},scanouts:vec![(Surface{bytes:4,pitch:4,height:1},(65536,65536),0x10000000)],
  verified:0,timings:[0;4],total_ns:0,max_ns:0,put:511,serial:1}
}
fn unchanged(c:&RetainedCopy){assert_eq!(c.put,511);assert_eq!(c.serial,1);assert_eq!(c.verified,0);assert_eq!(c.data.as_ref().unwrap().0,[1;4]);}
fn main(){
 let mut c=fresh(true);
 assert_eq!(c.stage::<()>(c.surface,|_|panic!("pending DMA must not lend staging")),Err(aluminos_display::Error::Device));
 assert!(!c.poll_upload().unwrap());unchanged(&c);assert!(c.pending.is_some());
 c.commands=2;c.host.0.set(30);
 assert!(!c.poll_upload().unwrap());unchanged(&c);assert_eq!(c.irq.calls,0); // Fence alone is insufficient.
 assert_eq!(c.stage::<()>(c.surface,|_|panic!("nonempty FIFO must not lend staging")),Err(aluminos_display::Error::Device));
 c.get=0;c.host.0.set(40);assert!(c.poll_upload().unwrap());
 assert_eq!(c.irq.calls,1);assert_eq!((c.put,c.serial,c.verified),(0,2,1));assert_eq!(c.timings,[5,20,10,0]);
 assert!(c.pending.is_none());assert!(!c.failed);
 c.stage(c.surface,|bytes|{bytes.fill(7);Ok(())}).unwrap();assert_eq!(c.data.as_ref().unwrap().0,[7;4]);
 assert_eq!(c.stage::<()>(c.surface,|_|Err(aluminos_display::Error::InvalidFrame)),Err(aluminos_display::Error::InvalidFrame));
 assert!(c.data.is_some()); // Rejected source keeps the DMA allocation owned.
 for fault in 0..4 {
  let mut c=fresh(true);
  match fault {0=>c.host.0.set(111),1=>{c.commands=2;c.get=0;c.readback.as_mut().unwrap().0[0]=9;},2=>c.host.0.set(9),_=>{c.commands=2;c.get=0;c.irq.fail=true;}}
  assert!(c.poll_upload().is_err());assert!(c.failed);unchanged(&c);
  assert!(c.data.is_some()&&c.readback.is_some());
  assert!(c.poll_upload().is_err());
  assert_eq!(c.stage::<()>(c.surface,|_|panic!("failed DMA must not lend staging")),Err(aluminos_display::Error::Device));
 }
 let mut c=fresh(false);c.commands=2;c.get=0;c.readback.as_mut().unwrap().0.fill(9);
 assert!(c.poll_upload().unwrap());assert_eq!(c.verified,0);
}
'''
parent=root/'target/nvidia-copy-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
src=out/'copy.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'copy')],check=True)
subprocess.run([str(out/'copy')],check=True,cwd=out)
