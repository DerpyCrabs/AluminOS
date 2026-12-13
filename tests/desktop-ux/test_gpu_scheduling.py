"""Exercise the production retirement/admission prefix under continuous motion."""
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

class GpuScheduling(unittest.TestCase):
    def test_page_raster_gets_a_turn_between_busy_compositor_frames(self):
        source=(ROOT/'kernel/src/browser_owner.rs').read_text()
        start=source.index('    fn poll_input(&self)->bool {')
        end=source.index('        let progressed;',start)
        prefix=source[start:end].replace('fn poll_input(&self)->bool','fn poll_prefix(&self)')+'    }\n'
        fixture=r'''
use std::sync::{Mutex,atomic::{AtomicU64, Ordering}};
mod desktop_window {pub fn tick(_: &super::Owner)->bool{false}}
#[derive(Default)]
struct Model {pending:bool,ready:bool,painting:bool,painted:u64,adopted:u64,retired:u64,shell_revision:u64}
static GPU:Mutex<Model>=Mutex::new(Model{pending:true,ready:false,painting:false,painted:0,adopted:0,retired:0,shell_revision:0});
impl Model {
 fn poll(&mut self)->Result<Option<(usize,u64,u64,u64,u64,u64,bool)>,i32> {
  if !self.pending || !self.ready{return Ok(None)}
  self.pending=false;self.retired+=1;Ok(Some((0,1,0,0,1,0,false)))
 }
 fn has_visible_gpu_view(&self)->bool{true}
 fn select_refresh(&mut self,_:usize,_:u32)->Result<bool,i32>{Ok(!self.pending)}
 fn poll_painting(&mut self)->Result<Option<(u64,u64,u64,())>,i32> {
  if !self.painting{return Ok(None)}
  self.painting=false;self.painted+=1;Ok(Some((self.painted,1,0,())))
 }
 fn complete_gpu_frame(&mut self,_:usize,_:u64)->Result<(),i32>{Ok(())}
 fn adopt_gpu_image(&mut self,image:u64,_:&u64,_:u64,_:())->Result<(),i32>{assert_eq!(image,self.adopted+1);self.adopted=image;Ok(())}
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_gpu_renderer_pump()->bool {
 let mut gpu=GPU.lock().unwrap();
 if gpu.pending || gpu.painting{return false}
 gpu.painting=true;true
}
mod browser_guest {pub fn shutdown_requested()->bool{false}pub fn native_failure(_:std::fmt::Arguments) {}}
struct Host;
impl Host {fn now_ns(&self)->u64{1}}
struct Owner {host:Host, gpu:Option<()>, refresh_request:AtomicU64,
 last_occluded_gpu_pump:AtomicU64, output_timing:[((),AtomicU64);1]}
impl Owner {
 fn assert_state_context(&self){}
 fn die(&self)->!{panic!("unexpected native failure")}
 fn with_gpu<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 fn state<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 PREFIX
}
fn main() {
 let owner=Owner{host:Host,gpu:Some(()), refresh_request:AtomicU64::new(120),
 last_occluded_gpu_pump:AtomicU64::new(0),output_timing:[((),AtomicU64::new(60))]};
 owner.poll_prefix(); // An unretired composition still excludes recording.
 assert_eq!(GPU.lock().unwrap().painted,0);
 assert_eq!(owner.refresh_request.load(Ordering::Acquire),120);
 assert_eq!(owner.output_timing[0].1.load(Ordering::Acquire),60);
 for frame in 1..=120 {
  GPU.lock().unwrap().ready=true;
  owner.poll_prefix();
  assert_eq!(owner.refresh_request.load(Ordering::Acquire),0);
  assert_eq!(owner.output_timing[0].1.load(Ordering::Acquire),120);
  let mut gpu=GPU.lock().unwrap();
  assert_eq!(gpu.shell_revision,1);
  assert_eq!(gpu.retired,frame);
  assert_eq!(gpu.adopted,frame,"continuous window motion starved page raster");
  gpu.pending=true; // Input immediately submits the next composition.
 }
}
'''
        self.run_rust(fixture, prefix)

    def test_blocked_window_does_not_hold_other_windows_or_their_receipts(self):
        source = (ROOT/'kernel/src/desktop_window.rs').read_text()
        owner = (ROOT/'kernel/src/browser_owner.rs').read_text()
        poll = owner[owner.index('    fn poll(&self) {'):owner.index('    fn wait(&self, epoch:')]
        self.assertIn('desktop_window::sync_clipboard(self)', poll)
        tick = source[source.index('pub(crate) fn tick(owner:'):source.index('fn apply_update(')]
        self.assertNotIn('with_interaction', tick)
        self.assertNotIn('sync_clipboard', tick)
        production = source[source.index('enum Update {'):source.index('// Fence polling')]
        production += source[source.index('static PRESENTED:'):source.index('#[derive(Default)]\npub(crate) struct Windows')]
        production += source[source.index('static RESUME_PENDING:'):source.index('static CLOSED_WINDOWS:')]
        production += source[source.index('pub(crate) fn has_pending_updates()'):source.index('pub(crate) fn publish_software_frame(')]
        production += 'fn dispatch(owner:&BrowserOwner)->bool {\n' + tick[tick.index('    // A blocked head'):]
        self.run_rust(r'''
extern crate alloc;
use std::collections::{VecDeque,BTreeMap};
use std::sync::atomic::Ordering;
use std::cell::RefCell;
type Rect=();
type PublishedGpuImage=();
mod aluminos_scene { pub type Image=(); }
struct LocalLock<T>(std::sync::Mutex<T>);
impl<T> LocalLock<T> {
    const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))}
    fn with<R>(&self,f:impl FnOnce(&mut T)->R)->R{f(&mut self.0.lock().unwrap())}
}
static UPDATES: LocalLock<VecDeque<Update>>=LocalLock::new(VecDeque::new());
struct BrowserOwner(RefCell<Vec<u64>>, std::cell::Cell<usize>);
impl BrowserOwner {
    fn notify_input(&self) { self.1.set(self.1.get()+1); }
}
PREFIX
fn apply_update(owner:&BrowserOwner,index:usize,update:Update,retired:bool)->bool {
    if matches!(update,Update::Frame(1,..)) && !retired {
        UPDATES.with(|q|q.insert(index,update));
        return false;
    }
    owner.0.borrow_mut().push(update.window());
    true
}
fn main(){
    let owner=BrowserOwner(RefCell::new(Vec::new()), std::cell::Cell::new(0));
    let old=aluminos_desktop_chain_open();
    let new=aluminos_desktop_chain_open();
    assert_ne!(old,new);
    PRESENTED.with(|map|{map.insert(old,Some(0));map.insert(new,Some(0));});
    UPDATES.with(|q|q.extend([Update::Frame(1,old,1,true,0,(),None),
        Update::SoftwareFrame(1,0,(),()),Update::Frame(2,new,1,true,0,(),None),
        Update::Close(3),Update::Retire(4,4)]));
    for _ in 0..3 {assert!(dispatch(&owner));}
    assert!(!dispatch(&owner));
    assert_eq!(*owner.0.borrow(),[2,3,4]);
    assert_eq!(owner.1.get(),3);
    UPDATES.with(|q|q.push_back(Update::Retire(1,old)));
    for _ in 0..3 {assert!(dispatch(&owner));}
    assert_eq!(*owner.0.borrow(),[2,3,4,1,1,1]);
    assert_eq!(owner.1.get(),5);
    assert!(!has_pending_updates());
    reject(old);
    presented(old,3);
    assert!(aluminos_desktop_present_status(old,1)<0);
    assert_eq!(aluminos_desktop_present_status(new,1),1);
    presented(new,3);
    presented(new,1);
    assert_eq!(aluminos_desktop_present_status(new,3),0);
    assert_eq!(aluminos_desktop_present_status(new,4),1);
}
''', production)

    def run_rust(self, fixture, prefix):
        parent=ROOT/'target/gpu-scheduling-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (out/'main.rs').write_text(fixture.replace('PREFIX',prefix))
        with (out/'build.log').open('w') as log:
            subprocess.run(['rustc','--edition=2024',str(out/'main.rs'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
