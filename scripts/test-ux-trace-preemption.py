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
