#!/usr/bin/env python3
"""Execute the production scanout poll across independently delayed completions."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
source=(root/'kernel/src/nvidia/nvidia_probe.rs').read_text()
pending=source[source.index('enum PendingScanout {'):source.index('#[cfg(not(test))]\nimpl ScanoutDisplay')]
start=source.index('    fn poll_commit(')
poll=source[start:source.index('    fn begin_image(',start)]
display=(root/'kernel/src/nvidia/nvidia_display.rs').read_text()
error_start=display.rfind('#[derive',0,display.index('pub enum Error'))
error=display[error_start:display.index('\n',display.index('pub enum Error'))]
a=display.rfind('#[derive',0,display.index('pub enum PresentMode'))
progress=display[a:display.index('\n}',a)+2]
a=display.index('pub const WINDOW_NOTIFIER_PENDING:')
timestamp=display[a:display.index('pub const INSTANCE_BYTES:',a)]
fixture=r'''
#![allow(dead_code)]
use std::cell::{Cell,RefCell};
mod aluminos_acpi {pub mod host {
 #[derive(Debug)] pub enum HostError {Denied,Invalid,Internal}
 pub trait Host {fn now_ns(&self)->u64;}
}}
#[path="'''+str(root/'kernel/src/nvidia/nvidia_ce.rs')+r'''"] mod nvidia_ce;
mod nvidia_display {
'''+error+'\n'+progress+timestamp+r'''
}
#[derive(Debug)] enum Error {Host,DisplayCaps(nvidia_display::Error)}
impl From<aluminos_acpi::host::HostError> for Error {fn from(_:aluminos_acpi::host::HostError)->Self{Self::Host}}
struct Host(Cell<u64>);
impl aluminos_acpi::host::Host for Host {fn now_ns(&self)->u64{self.0.get()}}
struct Commands {host:Host,device:()}
struct Irq {acks:u32,fail:bool}
impl Irq {fn acknowledge_display(&mut self,_:(),window:u32)->Result<(),Error>{assert_eq!(window,3);if self.fail {return Err(Error::Host)}self.acks+=1;Ok(())}}
struct Copy {complete:bool,fail:bool,irq:Irq}
impl Copy {fn poll_upload(&mut self)->Result<bool,Error>{if self.fail {Err(Error::Host)}else{Ok(self.complete)}}}
struct Notifier {words:[u32;4],reads:Cell<u32>}
fn read_display_notifier(n:&Notifier,offset:usize)->Result<u32,Error>{n.reads.set(n.reads.get()+1);Ok(n.words[(offset-1024)/4])}
fn read_window_stamp(n:&Notifier,offset:usize,previous:u64)->Result<Option<u64>,Error>{
 nvidia_display::next_window_timestamp(previous,|at|read_display_notifier(n,offset+at))
}
'''+pending+r'''
struct ScanoutDisplay {
 window:u32,pending:Option<PendingScanout>,failed:bool,copy:Option<Box<Copy>>,commands:Commands,
 notifier:&'static mut Notifier,stamp:u64,current:usize,serial:u64,observed:RefCell<Vec<(u64,u64)>>,submits:u32,
}
impl ScanoutDisplay {
 fn observe(&self,kind:u64,value:u64){self.observed.borrow_mut().push((kind,value));}
 fn submit_flip(&mut self,next:usize)->Result<(),Error>{
  self.submits+=1;self.failed=false;
  self.pending=Some(PendingScanout::Flip{next,offset:1024,begun:false,mode:nvidia_display::PresentMode::Fifo,
   completion:nvidia_ce::ValueCompletion::new(4,self.commands.host.0.get(),100,4)});Ok(())
 }
'''+poll+r'''
}
fn fresh()->ScanoutDisplay {ScanoutDisplay {
 window:3,pending:Some(PendingScanout::Copy{next:1}),failed:false,copy:Some(Box::new(Copy{complete:false,fail:false,irq:Irq{acks:0,fail:false}})),
 commands:Commands{host:Host(Cell::new(10)),device:()},notifier:Box::leak(Box::new(Notifier{words:[0,0,1,u32::MAX],reads:Cell::new(0)})),
 stamp:1<<32,current:0,serial:7,observed:RefCell::new(vec![]),submits:0,
}}
fn unchanged(d:&ScanoutDisplay){assert_eq!(d.copy.as_ref().unwrap().irq.acks,0);assert_eq!((d.current,d.serial,d.stamp),(0,7,1<<32));assert!(d.observed.borrow().is_empty());}
fn main(){
 let mut d=fresh();assert!(!d.poll_commit().unwrap());unchanged(&d);
 assert_eq!(d.submits,0);assert_eq!(d.notifier.reads.get(),0);
 d.copy.as_mut().unwrap().complete=true;
 assert!(!d.poll_commit().unwrap());assert_eq!(d.submits,1);unchanged(&d);
 assert!(!d.poll_commit().unwrap());assert_eq!(d.notifier.reads.get(),1);unchanged(&d);
 d.notifier.words[0]=1<<30;d.notifier.words[2]=5;
 assert!(!d.poll_commit().unwrap());unchanged(&d); // BEGUN without a published stamp is not completion.
 d.notifier.words[3]=1;assert!(d.poll_commit().unwrap());
 assert_eq!((d.current,d.serial,d.stamp),(1,8,(1<<32)+5));
 assert_eq!(d.copy.as_ref().unwrap().irq.acks,1);
 assert_eq!(*d.observed.borrow(),[(29,(1<<32)+5)]);assert!(d.pending.is_none());
 assert!(d.poll_commit().is_err());assert_eq!(d.observed.borrow().len(),1);
 // Early boot must retire with a fully published high word of zero.
 let mut early=fresh();early.stamp=0;early.copy.as_mut().unwrap().complete=true;
 assert!(!early.poll_commit().unwrap());
 early.notifier.words=[1<<30,0,1,0];assert!(!early.poll_commit().unwrap());
 assert_eq!(early.current,0);assert_eq!(early.copy.as_ref().unwrap().irq.acks,0);
 early.notifier.words[2]=17;assert!(early.poll_commit().unwrap());
 assert_eq!((early.current,early.stamp),(1,17));
 let mut finished=fresh();finished.copy.as_mut().unwrap().complete=true;assert!(!finished.poll_commit().unwrap());
 finished.notifier.words=[2<<30,0,5,1];assert!(finished.poll_commit().unwrap());
 for fault in 0..5 {
  let mut d=fresh();d.copy.as_mut().unwrap().complete=true;assert!(!d.poll_commit().unwrap());
  match fault {
   0=>d.notifier.words=[(2<<30)|(1<<9),0,5,1], // A tearing FIFO flip cannot retire.
   1=>{d.notifier.words=[1<<30,0,0,1];assert!(!d.poll_commit().unwrap());unchanged(&d);
       d.commands.host.0.set(1_000_000_010);}, // A stale timestamp stays pending until the deadline.
   2=>d.commands.host.0.set(110),
   3=>d.commands.host.0.set(9),
   _=>{d.notifier.words=[1<<30,0,5,1];d.copy.as_mut().unwrap().irq.fail=true;},
  }
  assert!(d.poll_commit().is_err());assert!(d.failed);unchanged(&d);
  assert!(d.poll_commit().is_err());
 }
 let mut d=fresh();d.copy.as_mut().unwrap().fail=true;
 assert!(d.poll_commit().is_err());assert!(d.failed);assert_eq!(d.submits,0);unchanged(&d);
}
'''
parent=root/'target/nvidia-scanout-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
src=out/'scanout.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'scanout')],check=True)
subprocess.run([str(out/'scanout')],check=True,cwd=out)

# Exercise the production public transfer boundary, including its synchronous
# adapter, with independently delayed device completion and firmware failure.
a=source.index('    fn present_image(',source.index('impl aluminos_display::Display for RetainedDisplay'))
methods=source[a:source.rfind('\n}')]
a=source.index('enum PendingPresentation {')
owned=source[a:source.index('#[cfg(not(test))]',a)]
boundary=r'''
#![allow(dead_code)]
extern crate alloc;
mod aluminos_scene {pub type Image=std::rc::Rc<()>;}
fn image()->aluminos_scene::Image{std::rc::Rc::new(())}
mod aluminos_display {
 pub type DamageRect=();
 #[derive(Debug,PartialEq,Eq)] pub enum Error {Device}
 #[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct Presentation {pub copied_bytes:u64}
 #[derive(Debug,PartialEq,Eq)] pub enum PresentProgress {Pending,Complete(Presentation)}
}
use aluminos_display::{Error,PresentProgress,Presentation};
struct Copy {device:(),host:()}
#[derive(Default)] struct Control {active:usize,finishes:usize,fail:bool,delay:usize,cold:bool,start_fail:bool}
impl Control {
 fn begin_active(&mut self,_:(),_:())->Result<bool,()>{self.active+=1;if self.start_fail {Err(())}else{Ok(!self.cold)}}
 fn poll_finish(&mut self,_:(),_:())->Result<bool,()>{self.finishes+=1;if self.fail {Err(())}else{Ok(self.finishes>self.delay)}}
}
struct View {polls:usize,ready:usize,fail:bool,begin_fail:bool,begins:usize}
impl View {
 fn begin_image(&mut self,_:aluminos_scene::Image,damage:&[()])->Result<Presentation,Error>{
  self.begins+=1;if self.begin_fail {return Err(Error::Device);}Ok(Presentation{copied_bytes:if damage.is_empty(){0}else{4096}})
 }
 fn poll_commit(&mut self)->Result<bool,()>{self.polls+=1;if self.fail {Err(())}else{Ok(self.polls>=self.ready)}}
}
'''+owned+r'''
struct RetainedDisplay {render_lease:bool,presentation:Option<PendingPresentation>,copy:Copy,control:Control,view:View}
impl RetainedDisplay {
 fn render_scanout_acquired(&self)->bool{self.render_lease}
 fn primary<T>(&mut self,run:impl FnOnce(&mut View)->T)->T{run(&mut self.view)}
'''+methods+r'''
}
fn fresh()->RetainedDisplay{RetainedDisplay {render_lease:false,presentation:None,copy:Copy{device:(),host:()},
 control:Control::default(),view:View{polls:0,ready:3,fail:false,begin_fail:false,begins:0}}}
fn main(){
 let mut d=fresh();d.render_lease=true;
 assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));
 assert_eq!(d.begin_present(image(),&[]),Err(Error::Device));
 assert_eq!(d.present_image(image(),&[()]),Err(Error::Device));
 assert_eq!((d.view.begins,d.control.active,d.control.finishes),(0,0,0));
 assert!(d.presentation.is_none());
 d.render_lease=false;assert_eq!(d.present_image(image(),&[()]),Ok(Presentation{copied_bytes:4096}));
 let mut d=fresh();assert_eq!(d.poll_present(),Err(Error::Device));
 assert_eq!(d.begin_present(image(),&[()]),Ok(PresentProgress::Pending));
 assert_eq!(d.view.polls,0);assert_eq!(d.control.finishes,0);
 assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));
 assert_eq!(d.present_image(image(),&[]),Err(Error::Device));
 assert_eq!(d.view.begins,1);assert_eq!(d.control.active,1);
 for _ in 0..2 {assert_eq!(d.poll_present(),Ok(PresentProgress::Pending));assert_eq!(d.control.finishes,0);}
 assert_eq!(d.poll_present(),Ok(PresentProgress::Complete(Presentation{copied_bytes:4096})));
 assert_eq!(d.control.finishes,1);assert!(d.presentation.is_none());
 assert_eq!(d.poll_present(),Err(Error::Device));assert_eq!(d.control.finishes,1);
 let mut d=fresh();assert_eq!(d.present_image(image(),&[()]),Ok(Presentation{copied_bytes:4096}));
 assert_eq!(d.view.polls,3);assert_eq!(d.control.finishes,1);
 let mut d=fresh();assert_eq!(d.begin_present(image(),&[]),Ok(PresentProgress::Complete(Presentation{copied_bytes:0})));
 assert_eq!((d.view.polls,d.control.active,d.control.finishes),(0,0,0));
 let mut d=fresh();d.view.ready=1;d.control.delay=2;d.begin_present(image(),&[()]).unwrap();
 for _ in 0..2 {assert_eq!(d.poll_present(),Ok(PresentProgress::Pending));assert!(matches!(d.presentation,Some(PendingPresentation::Scanout{done:true,..})));assert_eq!(d.view.polls,1);assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));}
 assert_eq!(d.poll_present(),Ok(PresentProgress::Complete(Presentation{copied_bytes:4096})));assert_eq!(d.view.polls,1);
 let mut d=fresh();d.control.cold=true;d.control.delay=2;
 let owned=image();let receipt=std::rc::Rc::downgrade(&owned);
 assert_eq!(d.begin_present(owned,&[()]),Ok(PresentProgress::Pending));assert!(receipt.upgrade().is_some());
 d.control.fail=true;assert_eq!(d.poll_present(),Err(Error::Device));assert!(receipt.upgrade().is_some());assert_eq!(d.view.begins,0);
 let mut d=fresh();d.control.cold=true;d.control.delay=2;
 assert_eq!(d.begin_present(image(),&[()]),Ok(PresentProgress::Pending));assert_eq!(d.view.begins,0);assert_eq!(d.control.finishes,0);
 for _ in 0..2 {assert_eq!(d.poll_present(),Ok(PresentProgress::Pending));assert_eq!(d.view.begins,0);assert_eq!(d.view.polls,0);assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));}
 assert_eq!(d.poll_present(),Ok(PresentProgress::Pending));assert_eq!(d.view.begins,1);assert_eq!(d.view.polls,0);
 for _ in 0..2 {assert_eq!(d.poll_present(),Ok(PresentProgress::Pending));}
 assert_eq!(d.poll_present(),Ok(PresentProgress::Complete(Presentation{copied_bytes:4096})));assert_eq!(d.view.begins,1);
 let mut d=fresh();d.control.cold=true;d.begin_present(image(),&[()]).unwrap();d.control.fail=true;
 assert_eq!(d.poll_present(),Err(Error::Device));assert!(matches!(d.presentation,Some(PendingPresentation::Admission{..})));assert_eq!(d.view.begins,0);
 assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));
 for cold in [false,true] {
  let mut d=fresh();d.control.start_fail=true;
  assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));assert!(matches!(d.presentation,Some(PendingPresentation::Failed)));
  assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));assert_eq!(d.view.begins,0);assert_eq!(d.control.active,1);
  let mut d=fresh();d.control.cold=cold;d.view.begin_fail=true;
  if cold {assert_eq!(d.begin_present(image(),&[()]),Ok(PresentProgress::Pending));assert_eq!(d.poll_present(),Err(Error::Device));}
  else {assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));}
  assert!(matches!(d.presentation,Some(PendingPresentation::Failed)));assert_eq!(d.poll_present(),Err(Error::Device));assert_eq!(d.view.begins,1);
 }
 for firmware in [false,true] {
  let mut d=fresh();d.view.ready=1;d.view.fail=!firmware;d.control.fail=firmware;
  assert_eq!(d.begin_present(image(),&[()]),Ok(PresentProgress::Pending));
  assert_eq!(d.poll_present(),Err(Error::Device));assert!(d.presentation.is_some());
  assert_eq!(d.begin_present(image(),&[()]),Err(Error::Device));
  assert_eq!(d.poll_present(),Err(Error::Device));
  if firmware {assert_eq!(d.view.polls,1);} // Never poll a consumed flip twice.
 }
}
'''
src=out/'boundary.rs';src.write_text(boundary)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'boundary')],check=True)
subprocess.run([str(out/'boundary')],check=True,cwd=out)
