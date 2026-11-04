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
use std::sync::Mutex;
#[derive(Default)]
struct Model {pending:bool,ready:bool,painting:bool,painted:u64,adopted:u64,retired:u64}
static GPU:Mutex<Model>=Mutex::new(Model{pending:true,ready:false,painting:false,painted:0,adopted:0,retired:0});
impl Model {
 fn poll(&mut self)->Result<Option<(u64,u64,u64,u64,u64,bool)>,i32> {
  if !self.pending || !self.ready{return Ok(None)}
  self.pending=false;self.retired+=1;Ok(Some((1,0,0,1,0,false)))
 }
 fn poll_painting(&mut self)->Result<Option<(u64,u64,u64)>,i32> {
  if !self.painting{return Ok(None)}
  self.painting=false;self.painted+=1;Ok(Some((self.painted,1,0)))
 }
 fn complete_gpu_frame(&mut self,_:u64)->Result<(),i32>{Ok(())}
 fn adopt_gpu_image(&mut self,image:u64,_:&u64,_:u64)->Result<(),i32>{assert_eq!(image,self.adopted+1);self.adopted=image;Ok(())}
}
#[no_mangle]
extern "C" fn aluminos_gpu_renderer_pump()->bool {
 let mut gpu=GPU.lock().unwrap();
 if gpu.pending || gpu.painting{return false}
 gpu.painting=true;true
}
mod browser_guest {pub fn native_failure(_:std::fmt::Arguments) {}}
struct Host;
impl Host {fn now_ns(&self)->u64{1}}
struct Owner {host:Host}
impl Owner {
 fn assert_state_context(&self){}
 fn die(&self)->!{panic!("unexpected native failure")}
 fn with_gpu<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 fn state<T>(&self,f:impl FnOnce(&mut Model)->T)->T{f(&mut GPU.lock().unwrap())}
 PREFIX
}
fn main() {
 let owner=Owner{host:Host};
 owner.poll_prefix(); // An unretired composition still excludes recording.
 assert_eq!(GPU.lock().unwrap().painted,0);
 for frame in 1..=120 {
  GPU.lock().unwrap().ready=true;
  owner.poll_prefix();
  let mut gpu=GPU.lock().unwrap();
  assert_eq!(gpu.retired,frame);
  assert_eq!(gpu.adopted,frame,"continuous window motion starved page raster");
  gpu.pending=true; // Input immediately submits the next composition.
 }
}
'''
        parent=ROOT/'target/gpu-scheduling-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (out/'main.rs').write_text(fixture.replace(' PREFIX',prefix))
        with (out/'build.log').open('w') as log:
            subprocess.run(['/home/crab/.cargo/bin/rustc','--edition=2021','--cfg','feature="test-browser-mesa"','--cfg','feature="test-browser-skia"',str(out/'main.rs'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
