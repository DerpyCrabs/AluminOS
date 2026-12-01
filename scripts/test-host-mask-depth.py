"""Exercise actual depth readers with an interrupt arriving while their lock is held."""
from pathlib import Path
import subprocess
import os
import shutil
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[1]

class MaskDepth(unittest.TestCase):
    def test_depth_reader_defers_interrupt_until_lock_release(self):
        runtime=(ROOT/'arch/x86_64/runtime.rs').read_text()
        begin=runtime.index('    pub(crate) fn with_local_interrupts_masked')
        end=runtime.index('    #[derive(Clone, Copy)]',begin)
        helpers=runtime[begin:end]
        for name in ('arch/x86_64/runtime.rs','arch/x86_64/irq_local.rs','arch/aarch64/irq_local.rs'):
            with self.subTest(source=name):
                source=(ROOT/name).read_text();legacy=name.endswith('runtime.rs')
                begin=source.index('    pub(crate) fn '+('host_mask_depth()' if legacy else 'depth(&self)'))
                end=source.index('\n    }',begin)+6
                method=source[begin:end].replace('super::runtime::','').replace('super::super::','crate::')
                body=method if legacy else 'struct Local {stack:Lock} impl Local {fn check(&self)->Result<(),()>{Ok(())}'+method+'}'
                call='host_mask_depth()' if legacy else 'Local{stack:Lock}.depth().unwrap()'
                program=r'''
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering::SeqCst};
static MASKED:AtomicBool=AtomicBool::new(false);
static HELD:AtomicBool=AtomicBool::new(false);
static PENDING:AtomicBool=AtomicBool::new(false);
static DELIVERED:AtomicUsize=AtomicUsize::new(0);
type Error=();
mod smp{pub fn mappings_active()->bool{super::ADMITTED.load(super::SeqCst)}}
mod irq_local{pub fn current()->Result<SelfLocal,()>{Ok(SelfLocal)}pub struct SelfLocal;impl SelfLocal{pub fn depth(self)->Result<usize,()>{Ok(11)}}}
static ADMITTED:AtomicBool=AtomicBool::new(false);
struct Lock;struct Guard;
static HOST_MASKS:Lock=Lock;
impl Lock {fn lock(&self)->Guard {assert!(!HELD.swap(true,SeqCst));Guard}}
impl Guard {fn depth(&self)->usize {
 // A preempting interrupt/task would ask for this same token-stack lock.
 PENDING.store(true,SeqCst);
 assert!(MASKED.load(SeqCst),"IRQ can reenter the held Host token lock");
 7
}}
impl Drop for Guard {fn drop(&mut self){assert!(HELD.swap(false,SeqCst));}}
fn mask_local()->u64 {if MASKED.swap(true,SeqCst){0}else{512}}
fn restore_local(saved:u64) {
 assert!(!HELD.load(SeqCst),"interrupt restored while token lock is held");
 MASKED.store(saved==0,SeqCst);
 if saved!=0 && PENDING.swap(false,SeqCst){DELIVERED.fetch_add(1,SeqCst);}
}
HELPERS
BODY
fn main(){
 for initially_masked in [false,true] {
  MASKED.store(initially_masked,SeqCst);PENDING.store(false,SeqCst);DELIVERED.store(0,SeqCst);
  for _ in 0..1000 {assert_eq!(CALL,7);assert_eq!(MASKED.load(SeqCst),initially_masked);assert!(!HELD.load(SeqCst));}
  assert_eq!(DELIVERED.load(SeqCst),if initially_masked{0}else{1000});
 }
 ADMITTED_CHECK
}
'''.replace('HELPERS',helpers).replace('BODY',body).replace('CALL',call).replace('ADMITTED_CHECK','ADMITTED.store(true,SeqCst);assert_eq!(host_mask_depth(),11);' if legacy else '')
                parent=ROOT/'target/host-mask-depth-tests';parent.mkdir(parents=True,exist_ok=True)
                out=Path(tempfile.mkdtemp(prefix='run-',dir=parent));(out/'main.rs').write_text(program)
                with (out/'build.log').open('w') as log:
                    subprocess.run([os.environ.get('RUSTC') or shutil.which('rustc') or str(Path.home()/'.cargo/bin/rustc'),'--edition=2021',str(out/'main.rs'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
                subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
