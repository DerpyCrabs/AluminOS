#!/usr/bin/env python3
"""Production recorder must finish publishing before deferred local IRQ work."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
fixture=r'''
#![allow(dead_code)]
use std::sync::atomic::{AtomicUsize,Ordering};
static ENTRIES:AtomicUsize=AtomicUsize::new(0);
mod arch {pub mod runtime {
 pub fn with_local_interrupts_masked<R>(operation:impl FnOnce()->R)->R {
  let index=crate::ENTRIES.fetch_add(1,crate::Ordering::SeqCst);
  let result=operation();
  // Model a local interrupt pending during the protected operation. The
  // existing architecture guard restores delivery only after it returns.
  if index==0 {crate::ux_trace::record(2,22,3,4,5);}
  result
 }
}}
#[path="'''+str(root/'kernel/src/ux_trace.rs')+r'''"] mod ux_trace;
fn main() {
 ux_trace::record(1,10,3,4,5);
 assert_eq!(ENTRIES.load(Ordering::SeqCst),2);
 assert_eq!(ux_trace::BUFFER.sequence.load(Ordering::Acquire),2);
 assert_eq!(ux_trace::BUFFER.dropped.load(Ordering::Acquire),0);
 assert_eq!(ux_trace::revision(),2);
 for (i,kind) in [10,22].into_iter().enumerate() {
  let r=&ux_trace::BUFFER.records[i];
  assert_eq!(r.begin.load(Ordering::Acquire),i as u64+1);
  assert_eq!(r.end.load(Ordering::Acquire),i as u64+1);
  assert_eq!(r.kind.load(Ordering::Acquire),kind);
 }
}
'''
parent=root/'target/ux-trace-preemption-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(dir=parent,prefix='run-'))
(out/'trace.rs').write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(out/'trace.rs'),'-o',str(out/'trace')],check=True)
subprocess.run([str(out/'trace')],check=True)

# Exercise the real console guard with a pending local successor. Its serial
# critical section must finish before that successor can acquire the same lock.
source=(root/'kernel/src/application_runtime.rs').read_text()
start = source.index('fn with_console(')
console = source[start:source.index('\n}', start) + 2]
fixture=r'''
#![allow(dead_code)]
use std::{cell::UnsafeCell,sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
static MASKED:AtomicBool=AtomicBool::new(false);
static CALLS:AtomicUsize=AtomicUsize::new(0);
struct Services{console_busy:AtomicBool,console:UnsafeCell<board::Console>}
unsafe impl Sync for Services{}
static SERVICES:Services=Services{console_busy:AtomicBool::new(false),console:UnsafeCell::new(board::Console{writes:0})};
fn services()->Option<&'static Services>{Some(&SERVICES)}
mod board {pub struct Console{pub writes:usize}}
mod arch {pub mod runtime {
 pub fn with_local_interrupts_masked<R>(operation:impl FnOnce()->R)->R {
  let was=crate::MASKED.swap(true,crate::Ordering::SeqCst);
  let result=operation();crate::MASKED.store(was,crate::Ordering::SeqCst);
  if !was && crate::CALLS.fetch_add(1,crate::Ordering::SeqCst)==0 {
   assert!(!crate::SERVICES.console_busy.load(crate::Ordering::Acquire));
   assert!(crate::with_console((|c:&mut crate::board::Console|{assert_eq!(c.writes,1);c.writes+=1;}) as fn(&mut crate::board::Console)));
  }
  result
 }
}}
'''+console+r'''
fn main(){
 assert!(with_console(|c|{
  assert!(MASKED.load(Ordering::SeqCst));c.writes=1;
  assert!(!with_console(|_|panic!("recursive console admitted")));
  assert!(MASKED.load(Ordering::SeqCst));
 }));
 assert!(!MASKED.load(Ordering::SeqCst));
 assert_eq!(unsafe{(*SERVICES.console.get()).writes},2);
 SERVICES.console_busy.store(true,Ordering::Release);
 assert!(!with_console(|_|panic!("peer console admitted")));
 assert!(!MASKED.load(Ordering::SeqCst));
}
'''
(out/'console.rs').write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(out/'console.rs'),'-o',str(out/'console')],check=True)
subprocess.run([str(out/'console')],check=True)
