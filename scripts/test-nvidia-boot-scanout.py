#!/usr/bin/env python3
"""Execute production scanout planning and initialization with delayed CE retirement."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
source = (root / 'kernel/src/nvidia/nvidia_probe.rs').read_text()
owner = source.index('impl RetainedCopy {')
a = source.index('    fn scanout_targets(', owner)
plan = source[a:source.index('    fn prepare(', a)]
a = source.index('    fn initialize_scanouts(', owner)
initialize = source[a:source.index('    /// The retained registration', a)]
a = source.index('    fn stage<T>(', owner)
stage = source[a:source.index('    fn initialize_scanouts(', a)]
fixture = r'''
extern crate alloc;
mod aluminos_display {#[derive(Debug)] pub enum Error {Device}}
mod aluminos_acpi {pub mod host {#[derive(Debug)] pub enum HostError {Invalid}}}
mod nvidia_display {
 #[derive(Clone,Copy,Debug,PartialEq)] pub struct Surface {pub bytes:usize,pub pitch:u32,pub height:u32}
}
#[derive(Debug)] enum Error {Invalid,Hardware}
impl From<aluminos_acpi::host::HostError> for Error {
 fn from(_:aluminos_acpi::host::HostError)->Self {Self::Invalid}
}
use nvidia_display::Surface;
struct Buffer(Vec<u8>);
impl Buffer {unsafe fn reclaim_quiesced(self)->Self {self} fn publish(self)->Self {self}
 fn as_bytes_mut(&mut self)->&mut [u8] {&mut self.0}}
struct RetainedCopy {
 scanouts:Vec<(Surface,(u64,u64),u64)>,submitted:Vec<(Surface,(u64,u64))>,retired:usize,
 data:Option<Buffer>,surface:Surface,failed:bool,pending:Option<()>,polls:usize,fail_at:Option<usize>,exposed:bool,
}
impl RetainedCopy {
 const DEST:[u64;2]=[0x10000000,0x18000000];
''' + plan + stage + initialize + r'''
 fn begin_upload_surface(&mut self,surface:Surface,extent:(u64,u64),verify:bool)->Result<(),Error> {
  assert!(!verify);assert!(self.pending.is_none());assert!(!self.exposed);
  assert_eq!(self.retired,self.submitted.len());
  self.submitted.push((surface,extent));self.pending=Some(());self.polls=0;Ok(())
 }
 fn poll_upload(&mut self)->Result<bool,Error> {
  assert!(self.pending.is_some());assert!(!self.exposed);self.polls+=1;
  if self.fail_at==Some(self.retired) {return Err(Error::Hardware)}
  if self.polls<3 {return Ok(false)}
  self.pending=None;self.retired+=1;Ok(true)
 }
 fn expose(&mut self)->Result<(),Error> {
  self.initialize_scanouts()?;
  assert_eq!(self.retired,self.scanouts.len());assert!(self.pending.is_none());self.exposed=true;Ok(())
 }
}
fn targets()->Vec<(Surface,[(u64,u64);2])> {
 vec![(Surface{bytes:65536,pitch:1024,height:64},[(0x100000,65536),(0x110000,65536)]),
      (Surface{bytes:131072,pitch:2048,height:64},[(0x200000,131072),(0x220000,131072)])]
}
fn fresh()->RetainedCopy {RetainedCopy {scanouts:RetainedCopy::scanout_targets(&targets()).unwrap(),
 submitted:vec![],retired:0,data:Some(Buffer(vec![0;131072])),surface:targets()[0].0,failed:false,pending:None,polls:0,fail_at:None,exposed:false}}
#[test] fn all_outputs_keep_distinct_owned_destinations_and_geometry() {
 let targets=targets();let planned=RetainedCopy::scanout_targets(&targets).unwrap();assert_eq!(planned.len(),4);
 for (i,&(surface,extent,va)) in planned.iter().enumerate() {
  assert_eq!(surface,targets[i/2].0);assert_eq!(extent,targets[i/2].1[i%2]);
  assert_eq!(va,0x10000000+i as u64*0x8000000);
 }
}
#[test] fn invalid_or_overlapping_backing_is_rejected() {
 assert!(RetainedCopy::scanout_targets(&[]).is_err());
 for mutation in 0..5 {
  let mut t=targets();match mutation {
   0=>t[1].1[0]=(0x100000,131072),1=>t[0].1[0].1=4096,
   2=>t[0].1[0].0+=1,3=>t[0].1[0].1=0x8001000,
   _=>t[0].1[0].0=(1<<37)-4096,
  }
  assert!(RetainedCopy::scanout_targets(&t).is_err(),"mutation {mutation}");
 }
}
#[test] fn every_initial_buffer_retires_before_next_submission_or_exposure() {
 let mut c=fresh();c.expose().unwrap();assert!(c.exposed);assert_eq!(c.retired,4);
 assert_eq!(c.submitted,targets().into_iter().flat_map(|(s,e)|e.into_iter().map(move|e|(s,e))).collect::<Vec<_>>());
}
#[test] fn failure_blocks_exposure_and_all_later_destinations() {
 for failed in 0..4 {
  let mut c=fresh();c.fail_at=Some(failed);assert!(c.expose().is_err());
  assert!(!c.exposed);assert_eq!(c.retired,failed);assert_eq!(c.submitted.len(),failed+1);assert!(c.pending.is_some());
 }
}
#[test] fn staging_uses_selected_output_geometry_and_cannot_reuse_pending_backing() {
 let mut c=fresh();let second=targets()[1].0;
 c.stage(second,|bytes| {assert_eq!(bytes.len(),second.bytes);bytes.fill(17);Ok(())}).unwrap();
 assert_eq!(c.surface,second);assert!(c.data.as_ref().unwrap().0.iter().all(|&b|b==17));
 c.pending=Some(());
 assert!(c.stage(targets()[0].0,|_|->Result<(),aluminos_display::Error>{panic!("pending DMA must not borrow staging")}).is_err());
 assert_eq!(c.surface,second);
 c.pending=None;
 let invalid=Surface {bytes:262144,pitch:4096,height:64};
 assert!(c.stage(invalid,|_|->Result<(),aluminos_display::Error>{panic!("unregistered geometry must not borrow staging")}).is_err());
 assert_eq!(c.surface,second);
}

'''
with tempfile.TemporaryDirectory(prefix='aluminos-boot-scanout-') as work:
    src = Path(work) / 'tests.rs'
    binary = Path(work) / 'tests'
    src.write_text(fixture)
    subprocess.run(['rustc', '--edition=2021', '--test', str(src), '-o', str(binary)], check=True)
    subprocess.run([str(binary)], check=True)
