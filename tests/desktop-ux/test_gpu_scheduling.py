"""Exercise the production retirement/admission prefix under continuous motion."""
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

class GpuScheduling(unittest.TestCase):
    def test_refresh_waits_for_retirement_and_services_display_during_motion(self):
        source=(ROOT/'kernel/src/browser_owner.rs').read_text()
        start=source.index('    fn poll_input(&self)->bool {')
        end=source.index('        let progressed;',start)
        prefix=source[start:end].replace('fn poll_input(&self)->bool','fn poll_prefix(&self)')+'    }\n'
        fixture=r'''
use std::sync::{Mutex,atomic::{AtomicU64, Ordering}};
mod desktop_window {pub fn tick(_: &super::Owner)->bool{false}}
#[derive(Default)]
struct Model {pending:bool,ready:bool,serviced:u64,retired:u64,shell_revision:u64}
static GPU:Mutex<Model>=Mutex::new(Model{pending:true,ready:false,serviced:0,retired:0,shell_revision:0});
impl Model {
 fn poll(&mut self)->Result<Option<(usize,u64,u64,u64,u64,u64,bool)>,i32> {
  if !self.pending || !self.ready{return Ok(None)}
  self.pending=false;self.retired+=1;Ok(Some((0,1,0,0,1,0,false)))
 }
 fn service_display(&mut self){self.serviced+=1;}
 fn select_refresh(&mut self,_:usize,_:u32)->Result<bool,i32>{Ok(!self.pending)}
 fn complete_gpu_frame(&mut self,_:usize,_:u64)->Result<(),i32>{Ok(())}
}
mod browser_guest {pub fn shutdown_requested()->bool{false}pub fn native_failure(_:std::fmt::Arguments) {}}
struct Host;
impl Host {fn now_ns(&self)->u64{1}}
struct Owner {host:Host, gpu:Option<()>, refresh_request:AtomicU64,
 output_timing:[((),AtomicU64);1]}
impl Owner {
 fn assert_state_context(&self){}
 fn has_gpu(&self)->bool{self.gpu.is_some()}
 fn die(&self)->!{panic!("unexpected native failure")}
 fn with_gpu<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 fn state<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 PREFIX
}
fn main() {
 let owner=Owner{host:Host,gpu:Some(()), refresh_request:AtomicU64::new(120),
 output_timing:[((),AtomicU64::new(60))]};
 owner.poll_prefix();
 assert_eq!(GPU.lock().unwrap().serviced,1);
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
  assert_eq!(gpu.serviced,frame+1);
  gpu.pending=true; // Input immediately submits the next composition.
 }
}
'''
        self.run_rust(fixture, prefix)

    def test_blocked_window_does_not_hold_other_windows(self):
        source = (ROOT/'kernel/src/desktop_window.rs').read_text()
        owner = (ROOT/'kernel/src/browser_owner.rs').read_text()
        poll = owner[owner.index('    fn poll(&self) {'):owner.index('    fn wait(&self, epoch:')]
        self.assertIn('desktop_window::sync_clipboard(self)', poll)
        tick = source[source.index('pub(crate) fn tick(owner:'):source.index('fn apply_update(')]
        self.assertNotIn('with_interaction', tick)
        self.assertNotIn('sync_clipboard', tick)
        production = source[source.index('enum Update {'):source.index('pub(crate) fn has_pending_updates(')]
        production += 'fn dispatch(owner:&BrowserOwner)->bool {\n' + tick[tick.index('    // A blocked head'):]
        self.run_rust(r'''
extern crate alloc;
use std::collections::VecDeque;
use std::cell::RefCell;
type Rect=();
type PublishedGpuImage=();
mod aluminos_scene { pub type Image=(); }
struct LocalLock<T>(std::sync::Mutex<T>);
impl<T> LocalLock<T> {
    const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))}
    fn with<R>(&self,f:impl FnOnce(&mut T)->R)->R{f(&mut self.0.lock().unwrap())}
}
struct BrowserOwner(RefCell<Vec<u64>>, std::cell::Cell<usize>);
impl BrowserOwner {
    fn notify_input(&self) { self.1.set(self.1.get()+1); }
}
fn has_pending_updates()->bool{UPDATES.with(|q|!q.is_empty())}
PREFIX
fn apply_update(owner:&BrowserOwner,index:usize,update:Update)->bool {
    if matches!(update,Update::Frame(1,..)) && owner.0.borrow().len()<3 {
        UPDATES.with(|q|q.insert(index,update));
        return false;
    }
    owner.0.borrow_mut().push(update.window());
    true
}
fn main(){
    let owner=BrowserOwner(RefCell::new(Vec::new()), std::cell::Cell::new(0));
    UPDATES.with(|q|q.extend([Update::Frame(1,1,()),
        Update::SoftwareFrame(1,0,vec![],false),Update::Frame(2,2,()),
        Update::Close(3),Update::Retire(4,4)]));
    for _ in 0..3 {assert!(dispatch(&owner));}
    assert_eq!(*owner.0.borrow(),[2,3,4]);
    assert_eq!(owner.1.get(),3);
    UPDATES.with(|q|q.push_back(Update::Retire(1,1)));
    for _ in 0..3 {assert!(dispatch(&owner));}
    assert_eq!(*owner.0.borrow(),[2,3,4,1,1,1]);
    assert_eq!(owner.1.get(),5);
    assert!(!has_pending_updates());
    assert!(!dispatch(&owner));
}
''', production)

    def run_rust(self, fixture, prefix):
        parent=ROOT/'target/gpu-scheduling-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (out/'main.rs').write_text(fixture.replace('PREFIX',prefix))
        with (out/'build.log').open('w') as log:
            rustc = ['rustc', '--edition=2024', out/'main.rs', '-o', out/'test']
            subprocess.run(rustc, stdout=log, stderr=subprocess.STDOUT, check=True)
        subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
