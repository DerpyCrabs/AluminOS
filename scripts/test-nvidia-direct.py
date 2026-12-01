#!/usr/bin/env python3
"""Execute production direct-scanout retirement against delayed/failing hardware."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
source=(root/'kernel/src/nvidia/nvidia_direct_scanout.rs').read_text()
methods=source[source.index('    pub unsafe fn render_begin_direct('):source.rfind('\n}')]
a=methods.index('    fn direct_failure(');b=methods.index('    pub fn render_unregister_direct',a)
methods=methods[:a]+'    fn direct_failure(&self,_:usize,error:Error)->Error {error}\n'+methods[b:]
fixture=r'''
#![allow(dead_code)]
extern crate alloc;
#[derive(Debug,PartialEq)] enum HostError {Denied,Invalid}
#[derive(Debug,PartialEq)] enum Error {Host(HostError),Hardware}
impl From<HostError> for Error {fn from(e:HostError)->Self {Self::Host(e)}}
mod display {#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum PresentMode {Fifo,Immediate}}
#[derive(Clone,Copy)] struct Entry {hash_offset:usize,object_offset:usize}
struct Image {memory:u64,output:usize,context:u32,surface:u32,entry:Entry}
struct Commands {device:(),host:()}
struct CopyEngine {device:(),host:()}
struct Control {failed:bool}
impl Control {fn active(&mut self,_:(),_:())->Result<(),Error>{Ok(())}
 fn poll_finish(&mut self,_:(),_:())->Result<bool,Error>{Ok(true)}}
struct Output {failed:bool,pending:Option<()>,direct_current:Option<u32>,direct_pending:Option<u32>,current:usize,stamp:u64}
struct View<'a> {current:usize,owner:&'a mut RetainedDisplay}
impl View<'_> {
 fn submit_surface_mode(&mut self,_:usize,_:Option<(u32,u32)>,mode:display::PresentMode)->Result<(),Error>{
  self.owner.last_mode=Some(mode);
  self.owner.outputs[0].pending=Some(());
  if self.owner.fail_submit {Err(Error::Hardware)} else {Ok(())}
 }
 fn poll_commit(&mut self)->Result<bool,Error>{
  if self.owner.fail_poll {return Err(Error::Hardware);}
  if self.owner.ready {self.owner.outputs[0].pending=None;self.owner.outputs[0].stamp+=1;}
  Ok(self.owner.ready)
 }
}
struct RetainedDisplay {control:Control,presentation:Option<()>,outputs:Vec<Output>,direct_images:Vec<Image>,
 copy:CopyEngine,display_table:Vec<u8>,last_mode:Option<display::PresentMode>,ready:bool,fail_submit:bool,fail_poll:bool,fail_write:bool}
impl RetainedDisplay {
 fn new()->Self {Self {control:Control{failed:false},presentation:None,
  outputs:vec![Output {failed:false,pending:None,direct_current:Some(10),direct_pending:None,current:0,stamp:1}],
  direct_images:vec![Image {memory:100,output:0,context:10,surface:1,entry:Entry{hash_offset:0,object_offset:8192}},
   Image {memory:200,output:0,context:20,surface:1,entry:Entry{hash_offset:8,object_offset:8224}}],
  copy:CopyEngine{device:(),host:()},display_table:vec![255;65536],last_mode:None,ready:false,fail_submit:false,fail_poll:false,fail_write:false}}
 fn with_output<T>(&mut self,_:usize,f:impl FnOnce(&mut View<'_>)->T)->T {f(&mut View{current:0,owner:self})}
 fn publish_direct_words(&mut self,_:usize,_:&[u32])->Result<(),Error>{if self.fail_write {Err(Error::Hardware)}else{Ok(())}}
'''+methods+r'''
}
#[test] fn old_and_new_images_are_pinned_until_flip_completion() {
 let mut d=RetainedDisplay::new();unsafe {d.render_begin_direct(0,20,display::PresentMode::Immediate)}.unwrap();
 assert_eq!(d.outputs[0].direct_current,Some(10));assert_eq!(d.outputs[0].direct_pending,Some(20));
 assert!(d.render_unregister_direct(10).is_err());assert!(d.render_unregister_direct(20).is_err());
 assert_eq!(d.render_poll_direct(0).unwrap(),None);assert_eq!(d.direct_images.len(),2);
 d.ready=true;assert_eq!(d.render_poll_direct(0).unwrap(),Some(2));
 d.render_unregister_direct(10).unwrap();assert_eq!(d.direct_images.len(),1);
 assert!(d.render_unregister_direct(20).is_err());assert_eq!(d.outputs[0].direct_current,Some(20));
 assert!(d.display_table[0..8].iter().all(|v|*v==0));
 assert!(d.display_table[8192..8224].iter().all(|v|*v==0));
 assert_eq!(d.display_table[8],255);
}
#[test] fn layout_transitions_use_fifo_without_throttling_steady_flips() {
 for transition in 0..3 {
  let mut d=RetainedDisplay::new();
  if transition==0 {d.outputs[0].direct_current=None;}
  if transition==1 {d.direct_images[1].surface=2;}
  unsafe {d.render_begin_direct(0,20,display::PresentMode::Immediate)}.unwrap();
  assert_eq!(d.last_mode,Some(if transition<2 {display::PresentMode::Fifo}else{display::PresentMode::Immediate}));
 }
 let mut d=RetainedDisplay::new();
 unsafe {d.render_begin_direct(0,0,display::PresentMode::Immediate)}.unwrap();
 assert_eq!(d.last_mode,Some(display::PresentMode::Fifo));
}
#[test] fn restoring_pitch_retires_the_final_image() {
 let mut d=RetainedDisplay::new();unsafe {d.render_begin_direct(0,0,display::PresentMode::Fifo)}.unwrap();
 assert!(d.render_unregister_direct(10).is_err());d.ready=true;d.render_poll_direct(0).unwrap();
 assert_eq!(d.outputs[0].direct_current,None);d.render_unregister_direct(10).unwrap();d.render_unregister_direct(20).unwrap();
 assert!(d.direct_images.is_empty());
}
#[test] fn uncertain_submission_or_completion_cannot_release_images() {
 for failure in 0..2 {
  let mut d=RetainedDisplay::new();d.fail_submit=failure==0;d.fail_poll=failure==1;
  let result=unsafe {d.render_begin_direct(0,20,display::PresentMode::Immediate)};
  if failure==0 {assert!(result.is_err());}else{result.unwrap();assert!(d.render_poll_direct(0).is_err());}
  assert!(d.control.failed);assert_eq!(d.outputs[0].direct_pending,Some(20));
  assert!(d.render_unregister_direct(10).is_err());assert!(d.render_unregister_direct(20).is_err());
  assert_eq!(d.direct_images.len(),2);
 }
}
#[test] fn invalid_contexts_and_failed_unpublication_preserve_ownership() {
 let mut d=RetainedDisplay::new();
 for (output,context) in [(1,20),(0,30),(0,10)] {assert!(unsafe {d.render_begin_direct(output,context,display::PresentMode::Immediate)}.is_err());}
 assert_eq!(d.outputs[0].direct_pending,None);assert!(!d.control.failed);
 d.fail_write=true;assert!(d.render_unregister_direct(20).is_err());assert!(d.control.failed);
 assert_eq!(d.direct_images.len(),2);assert_eq!(d.display_table[8],255);
}
'''
with tempfile.TemporaryDirectory(prefix='aluminos-direct-scanout-') as work:
    source=Path(work)/'fixture.rs';binary=Path(work)/'fixture'
    source.write_text(fixture)
    subprocess.run(['rustc','--edition=2024','--test',str(source),'-o',str(binary)],check=True)
    subprocess.run([str(binary)],check=True)
