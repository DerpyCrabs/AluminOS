#!/usr/bin/env python3
"""Execute the production compositor drain against publication/presentation ports."""
from pathlib import Path
import subprocess
import tempfile
ROOT=Path(__file__).resolve().parents[1]
source=(ROOT/'kernel/src/browser_owner.rs').read_text()
start=source.index('    fn composite_frame(&self,')
method=source[start:source.index('    pub fn irq_mask(',start)]
services=(ROOT/'kernel/src/browser_services.rs').read_text()
start=services.index('    pub fn present_image(')
wrapper=services[start:services.index('    /// Validate and retain a producer image',start)]
wrapper=wrapper.replace('aluminos_scene::Image','u64').replace('alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>','Rc<Capture>')
fixture=r'''
#![allow(dead_code)]
use std::cell::RefCell;
use std::rc::Rc;
thread_local! {static EVENTS:RefCell<Vec<(u64,u64)>>=RefCell::new(vec![]);}
fn note(kind:u64,view:u64) {EVENTS.with(|e|e.borrow_mut().push((kind,view)));}
mod ux_trace {pub fn record(_:u64,kind:u64,view:u64,_:u64,_:u64){super::note(kind,view);}}
mod browser_guest {pub fn native_failure(_:std::fmt::Arguments) {}}
mod browser_services {
 pub struct FrameSignals {pub publications:Vec<(u64,u64)>,pub inputs:Vec<(u64,bool)>}
}
struct Capture {view:u64}
mod shell_frames {pub struct Ready {pub capture:super::Rc<super::Capture>,pub image:u64,pub revision:u64}}
use shell_frames::Ready;
struct Frames {ready:Vec<Ready>}
impl Frames {
 fn take_ready(&mut self)->Vec<Ready>{std::mem::take(&mut self.ready)}
 fn retire(&mut self,_:impl Fn(u64)->bool)->Vec<Ready>{vec![]}
}
struct Lock<T>(RefCell<T>);
impl<T> Lock<T>{fn lock(&self)->std::cell::RefMut<'_,T>{self.0.borrow_mut()}}
struct Host;
impl Host {fn now_ns(&self)->u64{0}}
struct State {fail:bool}
impl State {
 fn accepts_view(&self,view:u64)->bool{view!=99}
 fn adopt_image(&mut self,view:u64,image:u64,capture:Option<Rc<Capture>>)->Result<bool,()> {
  assert_eq!(capture.unwrap().view,view);note(1,view);Ok(image!=0)
 }
 fn render(&mut self){note(4,0);}
 fn present_output(&mut self,_:&(),_:&Host)->Result<(),()>{note(2,0);if self.fail{Err(())}else{Ok(())}}
 fn observe_shell_scanout(&mut self,_:u64){note(3,0);}
 fn queue_output(&mut self,r:&(),h:&Host,signals:browser_services::FrameSignals)->Result<(),()> {
  self.present_output(r,h)?;
  self.observe_shell_scanout(0);
  for (view,revision) in signals.publications {note(if revision==0 {9}else{14},view);}
  if !signals.inputs.is_empty(){note(42,0);} Ok(())
 }
'''+wrapper+r'''
}
struct Owner {shell_frames:Lock<Frames>,state:RefCell<State>,surfaces:(),host:&'static Host}
impl Owner {
 fn assert_state_context(&self){}
 fn irq_mask(&self){}
 fn state<T>(&self,f:impl FnOnce(&mut State)->T)->T{f(&mut self.state.borrow_mut())}
 fn die(&self)->!{panic!("publication failure")}
'''+method+r'''
}
fn run(entries:&[(u64,u64,u64)],input:Option<bool>,fail:bool)->Vec<(u64,u64)> {
 EVENTS.with(|e|e.borrow_mut().clear());
 let owner=Owner{shell_frames:Lock(RefCell::new(Frames{ready:entries.iter().map(|&(view,image,revision)|Ready{capture:Rc::new(Capture{view}),image,revision}).collect()})),state:RefCell::new(State{fail}),surfaces:(),host:&Host};
 let mut frames=owner.shell_frames.lock().take_ready();
 let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||owner.state(|s|
  owner.composite_frame(s,&mut frames,|_|{if input.is_some(){note(5,0);}input.map(|redraw|(123,redraw))}))));
 assert_eq!(result.is_err(),fail);
 if !fail {assert_eq!(result.unwrap(),input.is_some() || entries.iter().any(|&(view,image,_)|view!=99 && image!=0));}
 EVENTS.with(|e|std::mem::take(&mut *e.borrow_mut()))
}
fn main(){
 let mut state=State{fail:false};
 assert!(!state.present_image(1,0,Some(Rc::new(Capture{view:1}))).unwrap());
 assert!(state.present_image(1,1,Some(Rc::new(Capture{view:1}))).unwrap());
 EVENTS.with(|e|assert_eq!(*e.borrow(),vec![(1,1),(1,1),(4,0)]));
 // Latest independent surfaces share one physical commit; acknowledgement is
 // emitted only after it, in the same established reverse-drain order.
 assert_eq!(run(&[(1,1,10),(2,1,0),(3,1,20)],None,false),vec![(1,3),(1,2),(1,1),(4,0),(2,0),(3,0),(14,3),(9,2),(14,1)]);
 assert!(run(&[],None,false).is_empty());
 assert_eq!(run(&[(99,1,1),(2,0,2)],None,false),vec![(1,2)]);
 assert_eq!(run(&[(1,1,1),(2,0,2)],None,false),vec![(1,2),(1,1),(4,0),(2,0),(3,0),(14,1)]);
 assert_eq!(run(&[(1,1,1),(2,1,2)],None,true),vec![(1,2),(1,1),(4,0),(2,0)]);
 // Input and ready producer images must share exactly one render and one
 // presentation, with both classes of acknowledgements after that commit.
 assert_eq!(run(&[(1,1,10),(2,1,0)],Some(true),false),vec![(1,2),(1,1),(5,0),(4,0),(41,0),(2,0),(3,0),(9,2),(14,1),(42,0)]);
 assert_eq!(run(&[],Some(true),false),vec![(5,0),(4,0),(41,0),(2,0),(3,0),(42,0)]);
 assert_eq!(run(&[],Some(false),false),vec![(5,0),(42,0)]);
 assert_eq!(run(&[(1,1,10)],Some(false),false),vec![(1,1),(5,0),(4,0),(2,0),(3,0),(14,1),(42,0)]);
 assert_eq!(run(&[(1,1,10)],Some(true),true),vec![(1,1),(5,0),(4,0),(41,0),(2,0)]);

}
'''
parent=ROOT/'target/compositor-batch-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(dir=parent,prefix='run-'))
src=out/'batch.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'batch')],check=True)
subprocess.run([str(out/'batch')],check=True,cwd=out)
start=source.index('pub extern "C" fn aluminos_compositor_v1_tick()')
tick=source[start:source.index('\n}',start)+2]
start=source.index('    pub(crate) fn notify_compositor(')
notify=source[start:source.index('\n    }',start)+6]
tick_fixture='#[path="'+str(ROOT/'kernel/src/compositor_deadline.rs')+'"] mod compositor_deadline;\n'+r'''
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
static INPUT:AtomicBool=AtomicBool::new(false);
static POLLS:AtomicU64=AtomicU64::new(0);
static ARRIVAL:AtomicBool=AtomicBool::new(false);
static NOTIFIES:AtomicU64=AtomicU64::new(0);
static WAITS:AtomicU64=AtomicU64::new(0);
static PARKS:AtomicU64=AtomicU64::new(0);
struct Id(u64);impl Id{fn get(self)->u64{self.0}}
struct Wake;impl Wake{fn current_id(&self)->Result<Id,()>{Ok(Id(9))}}
struct Host;impl Host{fn now_ns(&self)->u64{100}}
struct Wait;impl Wait{
 fn notify(&self)->Result<usize,()>{NOTIFIES.fetch_add(1,Ordering::Relaxed);Ok(1)}
 fn get(&self)->Option<&Self>{Some(self)}
 fn wait(&self,epoch:&AtomicU64,observed:u64,deadline:Option<u64>)->Result<(),()>{
  assert_eq!(deadline,Some(4_000_100));WAITS.fetch_add(1,Ordering::Relaxed);
  if epoch.load(Ordering::Acquire)==observed {PARKS.fetch_add(1,Ordering::Relaxed);} Ok(())
 }
}
struct Owner{compositor:AtomicU64,compositor_stop:AtomicU64,wake:Wake,compositor_epoch:AtomicU64,compositor_deadline:AtomicU64,compositor_wait:Wait,host:Host}
impl Owner{
 fn check(&self){}
 fn die(&self)->!{panic!("owner mismatch")}
 fn retire_compositor(&self)->bool{self.compositor_stop.load(Ordering::Acquire)==2}
 fn idle_deadline(&self,_:u64)->Option<u64>{compositor_deadline::next(self.host.now_ns(),0)}
 fn poll_input(&self)->bool{
  POLLS.fetch_add(1,Ordering::Relaxed);
  if ARRIVAL.load(Ordering::Relaxed){self.compositor_epoch.fetch_add(1,Ordering::Release);}
  INPUT.load(Ordering::Relaxed)
 }
}
static OWNER:Owner=Owner{compositor:AtomicU64::new(9),compositor_stop:AtomicU64::new(0),wake:Wake,compositor_epoch:AtomicU64::new(0),compositor_deadline:AtomicU64::new(0),compositor_wait:Wait,host:Host};
struct Services;impl Services{fn get(&self)->&'static Owner{&OWNER}}
static SERVICES:Services=Services;
'''+tick+'\nimpl Owner {\n'+notify+'\n}\n'+r'''
fn main(){
 let epoch=OWNER.compositor_epoch.load(Ordering::Relaxed);OWNER.notify_compositor();
 assert_eq!(OWNER.compositor_epoch.load(Ordering::Acquire),epoch+1);
 assert_eq!(NOTIFIES.load(Ordering::Relaxed),1);
 for (input,arrival,waits,parks) in [(false,false,1,1),(true,false,0,0),(false,true,1,0)]{
  INPUT.store(input,Ordering::Relaxed);POLLS.store(0,Ordering::Relaxed);
  ARRIVAL.store(arrival,Ordering::Relaxed);WAITS.store(0,Ordering::Relaxed);PARKS.store(0,Ordering::Relaxed);
  assert_eq!(aluminos_compositor_v1_tick(),1);
  assert_eq!(WAITS.load(Ordering::Relaxed),waits);
  assert_eq!(PARKS.load(Ordering::Relaxed),parks,"arrival between poll and wait must not sleep");
  assert_eq!(POLLS.load(Ordering::Relaxed),1,"publication must not skip input polling");
 }
 POLLS.store(0,Ordering::Relaxed);WAITS.store(0,Ordering::Relaxed);
 OWNER.compositor_stop.store(1,Ordering::Release);assert_eq!(aluminos_compositor_v1_tick(),1);
 OWNER.compositor_stop.store(2,Ordering::Release);assert_eq!(aluminos_compositor_v1_tick(),2);
 assert_eq!(WAITS.load(Ordering::Relaxed),1);assert_eq!(POLLS.load(Ordering::Relaxed),0);
}
'''
src=out/'tick.rs';src.write_text(tick_fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'tick')],check=True)
subprocess.run([str(out/'tick')],check=True,cwd=out)

# GPU ownership replaces State.display with geometry-only metadata. Execute the
# real source snapshot and lookup to ensure that move cannot lose its MSI wake.
start=source.index('    pub(crate) fn display_wake_source(')
wake_method=source[start:source.index('\n    }',start)+6]
start=source.index('let display_irq=')
snapshot=source[start:source.index(';',start)+1]
wake_fixture=r'''
mod aluminos_platform {pub type IrqSource=u64;}
mod aluminos_display {pub trait Display {fn wake_source(&self)->Option<(usize,u64)>;}}
struct Device(Option<(usize,u64)>);
impl aluminos_display::Display for Device {fn wake_source(&self)->Option<(usize,u64)>{self.0}}
mod browser_gpu {pub enum Device {Nvidia(Box<super::Device>),Intel(())}}
struct Inputs {gpu:Option<browser_gpu::Device>,display:Box<dyn aluminos_display::Display>}
struct Owner {display_irq:Option<(usize,u64)>}
impl Owner {
'''+wake_method+r'''
}
fn main() {
 let display=Some((0,47));let gpu_irq=Some((3,91));
 for (gpu,expected) in [(None,display),(Some(browser_gpu::Device::Intel(())),None),
     (Some(browser_gpu::Device::Nvidia(Box::new(Device(gpu_irq)))),gpu_irq)] {
  let mut inputs=Inputs{gpu,display:Box::new(Device(display))};
'''+snapshot+r'''
  let device=inputs.gpu.take();
  let owner=Owner{display_irq};
  assert_eq!(owner.display_wake_source(),expected);
  assert!(inputs.gpu.is_none());
  drop(device);
 }
}
'''
src=out/'display-wake.rs';src.write_text(wake_fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'display-wake')],check=True)
subprocess.run([str(out/'display-wake')],check=True,cwd=out)

# A CPU scanout has already presented. Only an accelerated publication waits
# for a later compositor acknowledgement on its GPU owner.
start=source.index('fn trace_presented(')
trace=source[start:source.index('\n}',start)+2]
trace_fixture=r'''
use std::cell::RefCell;
use std::sync::OnceLock;
type Event=(u64,u64,u64);
thread_local! {static EVENTS:RefCell<Vec<Event>>=RefCell::new(Vec::new());}
fn event(tag:u64,a:u64,b:u64) {EVENTS.with_borrow_mut(|e|e.push((tag,a,b)));}
mod ux_trace {
 pub fn frame_revision()->u64{7}
 pub fn record(ns:u64,kind:u64,view:u64,revision:u64,_:u64){
  assert_eq!(kind,14);assert_eq!(revision,7);super::event(4,ns,view);
 }
}
struct State;
impl State {
 fn gpu_publication(&mut self,view:u64,revision:u64){event(1,view,revision);}
 fn observe_shell_scanout(&mut self,ns:u64){event(3,ns,0);}
}
struct Owner{gpu:Option<()>}
impl Owner{
 fn state(&self,call:impl FnOnce(&mut State)){call(&mut State);}
 fn notify_compositor(&self){event(2,0,0);}
}
struct Services;
static SERVICES:Services=Services;
impl Services{
 fn get(&self)->&'static Owner {
  static OWNER:OnceLock<Owner>=OnceLock::new();
  OWNER.get_or_init(||Owner{gpu:std::env::args().nth(1).map(|_|())})
 }
}
'''+trace+r'''
fn main(){
 trace_presented(17,21);
 let expected=if SERVICES.get().gpu.is_some(){vec![(1,21,7),(2,0,0)]}
              else{vec![(3,17,0),(4,17,21)]};
 EVENTS.with_borrow(|e|assert_eq!(e,&expected));
}
'''
src=out/'trace-presented.rs';src.write_text(trace_fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'trace-presented')],check=True)
for args in ([],['gpu']):
    subprocess.run([str(out/'trace-presented'),*args],check=True,cwd=out)
