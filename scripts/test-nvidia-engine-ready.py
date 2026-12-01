#!/usr/bin/env python3
"""Execute production channel readiness and retirement with controlled MMIO."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
source = (root / 'kernel/src/nvidia/nvidia_gr_channel.rs').read_text()
pending = source[source.index('struct Pending {'):source.index('\n', source.index('struct Pending {'))]
methods = source[source.index('    pub(super) fn poll(&mut self)'):source.index('    pub(super) fn completed(')]
gr = (root / 'kernel/src/nvidia/nvidia_gr.rs').read_text()
fifo_start = gr.index('pub fn fifo_passed(')
fifo = gr[fifo_start:gr.index('\n}', fifo_start)+2]
fixture = r'''
#![allow(dead_code)]
use std::cell::Cell;
#[path="'''+str(root / 'kernel/src/nvidia/nvidia_ce.rs')+r'''"] mod ce;
#[derive(Debug,PartialEq)] enum HostError {Denied,Invalid,Mapping}
#[derive(Debug)] enum Error {Host(HostError),GrQueue {class:u32,serial:u32,draining:bool,value:u32,fences:[u32;3],get:u32,next:u32,source:ce::PollError}}
impl From<HostError> for Error {fn from(e:HostError)->Self{Self::Host(e)}}
struct Commands {words:[[u32;3];8],reads:Cell<usize>,fail:bool}
fn read_display_notifier(c:&Commands,offset:usize)->Result<u32,Error>{
 c.reads.set(c.reads.get()+1);if c.fail {return Err(HostError::Mapping.into());}
 let offset=offset-8192;Ok(c.words[offset/16][(offset%16)/4])
}
mod gr {
 #[derive(Debug)] pub enum Error {Address}
'''+fifo+r'''
}
mod channel {
use super::*;
struct Host(Cell<u64>);
impl Host {fn now_ns(&self)->u64{self.0.get()}}
struct Class;
impl Class {fn id(&self)->u32{0xc797}}
'''+pending+r'''
struct Channel {
 host:Host,commands:Commands,class:Class,compute_engine:Option<u32>,copy_engine:Option<u32>,
 produced:u64,retired:u64,serial:u32,engine_serial:u32,issued:u32,
 pending:[Option<Pending>;8],pending_head:usize,pending_len:usize,failed:bool,get:u32,get_fail:bool,
}
impl Channel {
 const FENCE_STRIDE:usize=16;
 fn userd(&self,offset:usize,write:Option<u32>)->Result<u32,Error>{
  assert_eq!(offset,0x88);assert!(write.is_none());
  if self.get_fail {Err(HostError::Mapping.into())}else{Ok(self.get)}
 }
'''+methods+r'''
}
fn fresh(head:usize,count:usize,retired:u64)->Channel {
 let mut c=Channel{host:Host(Cell::new(20)),commands:Commands{words:[[0;3];8],reads:Cell::new(0),fail:false},class:Class,
 compute_engine:Some(1),copy_engine:Some(2),produced:retired+count as u64*2,retired,
 serial:0,engine_serial:0,issued:count as u32,pending:std::array::from_fn(|_|None),
 pending_head:head,pending_len:count,failed:false,get:(retired%512) as u32,get_fail:false};
 for i in 0..count {let serial=i as u32+1;let end=retired+(i as u64+1)*2;
  c.pending[(head+i)%8]=Some(Pending{next:(end%512) as u32,end,serial,fenced:false,
   completion:ce::ValueCompletion::new(serial,10,100,8)});
 }c
}
fn ready(c:&mut Channel,offset:usize){let slot=(c.pending_head+offset)%8;let serial=c.pending[slot].as_ref().unwrap().serial;c.commands.words[slot]=[serial;3];}
fn retained(c:&Channel,head:usize,count:usize,retired:u64){
 assert_eq!((c.pending_head,c.pending_len,c.retired,c.serial),(head,count,retired,0));
 assert_eq!(c.pending.iter().filter(|p|p.is_some()).count(),count);
}
pub fn run(){
 for (head,base) in [(0,0),(7,510)] {
  let mut c=fresh(head,2,base);
  assert!(!c.poll_engine_serial(2).unwrap());retained(&c,head,2,base);
  ready(&mut c,1); // A later release cannot bypass the oldest submission.
  assert!(!c.poll_engine_serial(2).unwrap());assert_eq!(c.engine_serial,0);
  let first=head;c.commands.words[first]=[1,0,1];
  assert!(!c.poll_engine_serial(1).unwrap()); // Compute is independently delayed.
  c.commands.words[first]=[1,1,0];assert!(!c.poll_engine_serial(1).unwrap());
  ready(&mut c,0);assert!(c.poll_engine_serial(2).unwrap());
  retained(&c,head,2,base);assert_eq!(c.engine_serial,2);
  assert!(c.pending.iter().flatten().all(|p|p.fenced));
  let reads=c.commands.reads.get();
  assert!(c.poll_engine_serial(1).unwrap());assert!(c.poll_engine_serial(2).unwrap());
  assert_eq!(c.commands.reads.get(),reads);
  assert!(!c.poll_serial(2).unwrap());retained(&c,head,2,base);
  c.get=((base+2)%512) as u32;
  assert!(!c.poll_serial(2).unwrap());assert_eq!((c.serial,c.retired,c.pending_len),(1,base+2,1));
  assert!(c.poll_engine_serial(1).unwrap());
  c.get=((base+4)%512) as u32;assert!(c.poll_serial(2).unwrap());
  assert_eq!((c.serial,c.retired,c.pending_len,c.pending_head),(2,base+4,0,(head+2)%8));
  assert!(c.pending.iter().all(Option::is_none));
  assert!(c.poll_serial(1).unwrap());assert!(c.poll_engine_serial(2).unwrap());
 }
 let mut c=fresh(0,1,0);
 for serial in [0,2,u32::MAX] {
  assert!(matches!(c.poll_engine_serial(serial),Err(Error::Host(HostError::Invalid))));
  assert!(matches!(c.poll_serial(serial),Err(Error::Host(HostError::Invalid))));
 }
 assert_eq!(c.commands.reads.get(),0);assert!(!c.failed);retained(&c,0,1,0);
 // Read failures, backwards clocks, timeout and missing records quarantine.
 for fault in 0..4 {
  let mut c=fresh(7,1,0);
  match fault {0=>c.commands.fail=true,1=>c.host.0.set(9),2=>c.host.0.set(110),_=>c.pending[7]=None}
  assert!(c.poll_engine_serial(1).is_err());assert!(c.failed);
  if fault!=3 {retained(&c,7,1,0);}
  assert!(matches!(c.poll_engine_serial(1),Err(Error::Host(HostError::Denied))));
  assert!(matches!(c.poll_serial(1),Err(Error::Host(HostError::Denied))));
 }
 // Frozen-clock observation budget is also bounded.
 let mut c=fresh(0,1,0);for _ in 0..7 {assert!(!c.poll_engine_serial(1).unwrap());}
 assert!(c.poll_engine_serial(1).is_err());assert!(c.failed);retained(&c,0,1,0);
 // Engine-ready receipts do not suppress the independent GET timeout.
 let mut c=fresh(0,1,0);ready(&mut c,0);assert!(c.poll_engine_serial(1).unwrap());
 c.host.0.set(2_000_000_020);assert!(c.poll_engine_serial(1).unwrap());
 assert!(matches!(c.poll_serial(1),Err(Error::GrQueue{draining:true,source:ce::PollError::Timeout,..})));
 assert!(c.failed);retained(&c,0,1,0);
 assert!(c.poll_engine_serial(1).is_err());
 // Invalid GET and MMIO errors also fail closed during full retirement.
 for invalid in [false,true] {
  let mut c=fresh(0,1,0);ready(&mut c,0);assert!(c.poll_engine_serial(1).unwrap());
  if invalid {c.get=512}else{c.get_fail=true}
  assert!(c.poll_serial(1).is_err());assert!(c.failed);retained(&c,0,1,0);
 }
}
}
fn main(){channel::run()}
'''
parent = root / 'target/nvidia-engine-ready-tests'
parent.mkdir(parents=True, exist_ok=True)
out = Path(tempfile.mkdtemp(prefix='run-', dir=parent))
src = out / 'engine-ready.rs'
src.write_text(fixture)
subprocess.run(['rustc', '--edition=2024', str(src), '-o', str(out / 'engine-ready')], check=True)
subprocess.run([str(out / 'engine-ready')], check=True, cwd=out)
