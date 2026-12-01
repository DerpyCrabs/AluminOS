#!/usr/bin/env python3
"""Execute production pending-output ownership and acknowledgement transitions."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
s=(root/'kernel/src/browser_services.rs').read_text()
a=s.index('    pub(crate) fn poll_pending_output(')
methods=s[a:s.index('    pub(crate) fn gpu_publication(',a)]
a=s.index('    pub fn present_surface<')
legacy=s[a:s.index('        let Some(body)',a)]+ '        let _=(address,registry,host,chrome_only); Ok(None)\n    }\n'
signals='#[path="'+str(root/'kernel/src/frame_signals.rs')+'"] mod frame_signals; use frame_signals::FrameSignals;\n'
a=s.index('struct PendingOutput {')
pending=s[a:s.index('struct Overlay {',a)]
fixture=r'''
#![allow(dead_code)]
extern crate alloc;
use std::cell::RefCell;
thread_local!{static EVENTS:RefCell<Vec<(u64,u64)>>=RefCell::new(vec![]);static LOGS:RefCell<Vec<String>>=RefCell::new(vec![]);}
fn note(kind:u64,value:u64){EVENTS.with(|e|e.borrow_mut().push((kind,value)));}
mod browser_diagnostics {pub fn verbose_diagnostics()->bool{true}}
mod browser_guest {pub fn native_failure(a:std::fmt::Arguments){super::LOGS.with(|l|l.borrow_mut().push(a.to_string()));}}
mod ux_trace {pub fn record(_:u64,k:u64,v:u64,_:u64,_:u64){super::note(k,v);}}
mod acpi_host {pub struct BootstrapHost;impl BootstrapHost{pub fn now_ns(&self)->u64{100}}}
mod native_surfaces {pub struct Registry<W>(pub W);}
mod aluminos_scene {
 #[derive(Clone)] pub struct Image(pub std::rc::Rc<()>);
 pub struct Frame;
 impl Frame {pub fn freeze(self)->Result<Image,()>{Ok(Image(std::rc::Rc::new(())))}}
 impl Image {pub fn try_into_frame(self)->Result<Frame,()>{
  if std::rc::Rc::strong_count(&self.0)!=1 {return Err(());} Ok(Frame)
 }}
}
mod aluminos_display {
 pub struct Presentation {pub copied_bytes:u64}
 pub enum PresentProgress {Pending,Complete(Presentation)}
}
use aluminos_display::PresentProgress;
use aluminos_scene::{Frame,Image};
struct Display {held:Option<Image>,polls:usize,ready:usize,fail:bool,immediate:bool}
impl Display {
 fn begin_present(&mut self,image:Image,_:&[()])->Result<PresentProgress,()>{
  assert!(self.held.is_none());note(25,0);
  if self.immediate {Ok(PresentProgress::Complete(aluminos_display::Presentation{copied_bytes:4096}))} else {self.held=Some(image);Ok(PresentProgress::Pending)}
 }
 fn poll_present(&mut self)->Result<PresentProgress,()>{
  self.polls+=1;if self.fail {return Err(());}
  if self.polls<self.ready {return Ok(PresentProgress::Pending);}
  self.held.take().ok_or(())?;note(29,0);Ok(PresentProgress::Complete(aluminos_display::Presentation{copied_bytes:4096}))
 }
}
struct OutputLayout(u64);
'''+signals+pending+r'''
struct State {
 accelerated:bool,gpu_dirty:bool,gpu_signals:FrameSignals,
 output:Option<Frame>,pending_output:Option<PendingOutput>,display:Display,
 chrome_only:bool,output_suspended:bool,output_damage:Vec<()>,layout:u64,shell_view:Option<u64>,view_id:u64,
}
impl State {
 fn accepts_view(&self,view:u64)->bool{view==1}
 fn output_layout(&self)->OutputLayout {OutputLayout(self.layout)}
 fn observe_output_layout(&mut self,_:u64,l:OutputLayout){note(18,l.0);}
 fn observe_shell_scanout(&mut self,_:u64){note(18,self.layout);}
 fn present_output<W:Copy+Eq>(&mut self,_:&native_surfaces::Registry<W>,_:&acpi_host::BootstrapHost)->Result<(),()>{note(2,0);Ok(())}
'''+methods+legacy+r'''
}
fn fresh()->State {EVENTS.with(|e|e.borrow_mut().clear());LOGS.with(|l|l.borrow_mut().clear());State {
 accelerated:false,gpu_dirty:false,gpu_signals:FrameSignals{publications:vec![],inputs:vec![]},
 output:Some(Frame),pending_output:None,display:Display{held:None,polls:0,ready:2,fail:false,immediate:false},
 chrome_only:false,output_suspended:false,output_damage:vec![()],layout:7,shell_view:None,view_id:1,
}}
static HOST:acpi_host::BootstrapHost=acpi_host::BootstrapHost;
fn signals()->FrameSignals {FrameSignals{publications:vec![(3,10)],inputs:vec![(50,true)]}}
fn events()->Vec<(u64,u64)>{EVENTS.with(|e|e.borrow().clone())}
fn main(){
 let mut s=fresh();s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();
 assert!(s.output.is_none());assert!(s.pending_output.is_some());assert_eq!(events(),[(25,0)]);LOGS.with(|l|assert!(l.borrow().is_empty()));
 assert!(s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).is_err());
 s.layout=99; // New model geometry must not be attributed to the old frame.
 assert!(!s.poll_pending_output().unwrap());assert!(s.output.is_none());assert_eq!(events(),[(25,0)]);
 assert!(s.poll_pending_output().unwrap());assert!(s.output.is_some());assert!(s.pending_output.is_none());
 assert_eq!(events(),[(25,0),(29,0),(18,7),(14,3),(42,0)]);
 LOGS.with(|l|assert_eq!(*l.borrow(),["surface-composition damage-rectangles=1 scanout-copy-bytes=4096"]));
 assert!(s.poll_pending_output().unwrap());assert_eq!(s.display.polls,2);
 assert_eq!(events().len(),5);
 let mut s=fresh();s.display.immediate=true;s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();
 assert!(s.output.is_some());assert!(s.pending_output.is_none());assert_eq!(events(),[(25,0),(18,7),(14,3),(42,0)]);
 let mut s=fresh();s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();s.display.fail=true;
 assert!(s.poll_pending_output().is_err());assert!(s.output.is_none());assert!(s.pending_output.is_some());assert!(s.display.held.is_some());
 assert_eq!(events(),[(25,0)]);
 let mut s=fresh();s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();s.finish_output().unwrap();
 assert!(s.output.is_some());assert_eq!(s.display.polls,2);
 let mut s=fresh();s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();
 assert_eq!(s.present_surface(1,0,&native_surfaces::Registry(()),&HOST,false),Ok(None));assert!(s.output.is_some());assert_eq!(s.display.polls,2);
 let mut s=fresh();s.shell_view=Some(2);s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();
 assert_eq!(s.present_surface(1,0,&native_surfaces::Registry(()),&HOST,false),Ok(None));assert!(s.output.is_none());assert_eq!(s.display.polls,0);
 let mut s=fresh();s.output_damage.clear();s.queue_output(&native_surfaces::Registry(()),&HOST,signals()).unwrap();
 assert!(s.pending_output.is_none());assert_eq!(s.display.polls,0);assert_eq!(events(),[(2,0),(18,7),(14,3),(42,0)]);
 EVENTS.with(|e|e.borrow_mut().clear());
 FrameSignals {publications:vec![],inputs:vec![(100,true),(101,true)]}.complete_outputs(200,&[(0,77)]);
 assert_eq!(events(),[(57,0),(56,0),(57,0),(56,0),(42,0),(42,0)]);
}
'''
parent=root/'target/compositor-async-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(prefix='run-',dir=parent));src=out/'async.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'async')],check=True)
subprocess.run([str(out/'async')],check=True,cwd=out)

# Execute the production seat accumulation/take block. Device boundaries and
# key/button release records must survive every not-ready tick in order.
owner=(root/'kernel/src/browser_owner.rs').read_text()
a=owner.index('                input.deferred_batches.append(')
seat=owner[a:owner.index('                let NativeSeat {routing,pending,..}',a)]
source=r'''
#[derive(Default)] struct Batches(Vec<Vec<u32>>);
#[derive(Default)] struct Seat {deferred_batches:Vec<Vec<u32>>,deferred_start:Option<u64>}
fn poll(input:&mut Seat,mut batches:Batches,ready:bool)->(Batches,Option<u64>){
'''+seat+r'''
 (batches,input_start)
}
fn main(){
 let mut seat=Seat{deferred_batches:vec![],deferred_start:Some(100)};
 let (b,s)=poll(&mut seat,Batches(vec![vec![1,2],vec![3]]),false);assert!(b.0.is_empty());assert_eq!(s,None);
 let (b,s)=poll(&mut seat,Batches(vec![vec![4,5]]),false);assert!(b.0.is_empty());assert_eq!(s,None);
 let (b,s)=poll(&mut seat,Batches(vec![vec![6]]),true);
 assert_eq!(b.0,vec![vec![1,2],vec![3],vec![4,5],vec![6]]);assert_eq!(s,Some(100));
 assert!(seat.deferred_batches.is_empty());assert_eq!(seat.deferred_start,None);
 let (b,s)=poll(&mut seat,Batches::default(),true);assert!(b.0.is_empty());assert_eq!(s,None);
}
'''
src=out/'seat.rs';src.write_text(source)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'seat')],check=True)
subprocess.run([str(out/'seat')],check=True,cwd=out)

# Exercise the GPU branch with overlapping output retirements: logical input
# remains admissible, without consuming either pending presentation.
poll=s[s.index('    pub(crate) fn poll_pending_output('):s.index('    fn complete_output(')]
source=r'''
#![allow(dead_code,unreachable_code)]
mod aluminos_display {pub enum PresentProgress {Pending,Complete(())}}
struct Display;
impl Display {fn poll_present(&mut self)->Result<aluminos_display::PresentProgress,()> {panic!("CPU display polled")}}
struct State {accelerated:bool,gpu_pending:[Option<u64>;2],pending_output:Option<()>,display:Display}
impl State {
fn complete_output(&mut self,_:())->Result<(),()> {panic!("GPU snapshot retired by input admission")}
''' + poll + r'''
}
fn main() {
 let mut s=State {accelerated:true,gpu_pending:[Some(1),Some(2)],pending_output:None,display:Display};
 for slots in [[Some(1),Some(2)],[None,Some(2)],[Some(3),Some(2)],[Some(3),None]] {
  s.gpu_pending=slots;
  assert!(s.poll_pending_output().unwrap());
  assert_eq!(s.gpu_pending,slots);
 }
}
'''
src=out/'gpu-input.rs';src.write_text(source)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'gpu-input')],check=True)
subprocess.run([str(out/'gpu-input')],check=True,cwd=out)
