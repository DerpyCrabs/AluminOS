"""Actual Host transactions must retire their borrow before IRQ/preemption resumes."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]

class HostTransactions(unittest.TestCase):
    def test_borrow_and_escaping_irq_tokens(self):
        source=(ROOT/'kernel/src/acpi_host.rs').read_text()
        admission=source[source.index('pub(crate) struct HostAdmission {'):source.index('/// Activity-grace bookkeeping')]
        method=source[source.index('        #[track_caller]\n        fn with<R>'):source.index("        /// Parent's sole foreground poll point")]
        locks=source[source.index('        fn spinlock_lock('):source.index('        fn interrupt_install(')]
        program=r'''
use std::{cell::UnsafeCell,sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
static MASKED:AtomicBool=AtomicBool::new(false);
static SAVED:AtomicUsize=AtomicUsize::new(0);
struct InterruptState(usize);
fn disable_mask()->InterruptState {
 let value=if MASKED.swap(true,Ordering::SeqCst){0}else{512};
 assert_eq!(SAVED.swap(value+1,Ordering::SeqCst),0);
 InterruptState(1)
}
fn restore_mask(state:InterruptState)->Result<(),()> {
 assert_eq!(state.0,1);assert!(!HOST.admission.busy.load(Ordering::SeqCst));
 let saved=SAVED.swap(0,Ordering::SeqCst);assert_ne!(saved,0);
 MASKED.store(saved==1,Ordering::SeqCst);Ok(())
}
mod arch {pub mod runtime {
 pub fn current_cpu_index()->Option<usize>{Some(0)}
 pub fn with_local_interrupts_masked<R>(f:impl FnOnce()->R)->R {
  struct Restore(bool);impl Drop for Restore {fn drop(&mut self){
   assert!(!super::super::HOST.admission.busy.load(super::super::Ordering::SeqCst),"resuming IRQ with a borrowed Host");
   super::super::MASKED.store(self.0,super::super::Ordering::SeqCst);
  }}
  let _restore=Restore(super::super::MASKED.swap(true,super::super::Ordering::SeqCst));f()
 }
}}
ADMISSION
struct Locks(Option<usize>);
impl Locks {fn get(&self,_:usize)->Result<&Option<usize>,()> {Ok(&self.0)} fn get_mut(&mut self,_:usize)->Result<&mut Option<usize>,()> {Ok(&mut self.0)}}
struct State {poisoned:bool,irq_depth:usize,work_depth:usize,locks:Locks,value:usize}
struct Spinlock(usize);
struct BootstrapHost {admission:HostAdmission,state:UnsafeCell<State>}
unsafe impl Sync for BootstrapHost {}
fn require_healthy_host(poisoned:bool){assert!(!poisoned);}
impl BootstrapHost {METHOD LOCKS}
static HOST:BootstrapHost=BootstrapHost{admission:HostAdmission::new(),state:UnsafeCell::new(State{poisoned:false,irq_depth:0,work_depth:0,locks:Locks(None),value:0})};
fn main(){
 for initially_masked in [false,true] {
  MASKED.store(initially_masked,Ordering::SeqCst);
  assert!(HOST.admission.foreground_available());
  HOST.with(|state|{
   assert!(MASKED.load(Ordering::SeqCst));
   assert!(!HOST.admission.counter_read_allowed());
   assert!(!HOST.admission.shared_read_allowed(0));
   assert!(HOST.admission.shared_mapping_allowed(1));
   state.value+=1;
  });
  assert!(HOST.admission.shared_mapping_allowed(0));
  assert_eq!(MASKED.load(Ordering::SeqCst),initially_masked);
  let token=HOST.spinlock_lock(&Spinlock(1));assert!(MASKED.load(Ordering::SeqCst));
  HOST.spinlock_unlock(&Spinlock(1),token);
  assert_eq!(MASKED.load(Ordering::SeqCst),initially_masked);
  assert!(std::panic::catch_unwind(||HOST.with(|_|panic!("transaction abort"))).is_err());
  assert_eq!(MASKED.load(Ordering::SeqCst),initially_masked);
  assert!(!HOST.admission.busy.load(Ordering::SeqCst));
 }
}
'''.replace('ADMISSION',admission).replace('METHOD',method).replace('LOCKS',locks)
        parent=ROOT/'target/host-transaction-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory);(out/'main.rs').write_text(program)
            subprocess.run([os.environ.get('RUSTC') or 'rustc','--edition=2024',str(out/'main.rs'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
