#!/usr/bin/env python3
"""Exercise the retained teardown timestamp wait using its production drain."""
from pathlib import Path
import subprocess
import tempfile
root = Path(__file__).resolve().parents[1]
source = (root/'kernel/src/nvidia/nvidia_retained_shutdown.rs').read_text()
wait = source[source.index('fn wait_blank_stamp('):]
display = (root/'kernel/src/nvidia/nvidia_display.rs').read_text()
drain = display[display.index('pub enum DrainError'):display.index('/// One core UPDATE')]
a=display.index('pub const WINDOW_NOTIFIER_PENDING:')
timestamp=display[a:display.index('pub const INSTANCE_BYTES:',a)]
probe=(root/'kernel/src/nvidia/nvidia_probe.rs').read_text()
a=probe.index('fn read_window_stamp(')
shared=probe[a:probe.index('#[cfg(not(test))]\nfn read_display_notifier',a)]
shared=shared.replace("crate::dma::DeviceBuffer<'_, '_, '_, '_>", 'RetainedBuffer')
fixture = r'''
#![allow(dead_code)]
use std::cell::Cell;
#[derive(Debug)] pub enum HostError {Invalid,Internal}
type Error=HostError;
mod aluminos_acpi {pub mod host {pub use crate::HostError;pub trait Host {fn now_ns(&self)->u64;}}}
mod acpi_host {
 pub struct BootstrapHost(pub std::cell::Cell<u64>);
 impl crate::aluminos_acpi::host::Host for BootstrapHost {fn now_ns(&self)->u64 {let n=self.0.get();self.0.set(n+250_000_000);n}}
}
mod nvidia_display {
'''+drain+timestamp+r'''
}
struct RetainedBuffer {delay:Cell<u32>,reads:Cell<u32>,stamp:u64,fail:bool}
fn read_display_notifier(n:&RetainedBuffer,at:usize)->Result<u32,HostError> {
 n.reads.set(n.reads.get()+1);
 if n.fail {return Err(HostError::Invalid);}
 assert!(at==296 || at==300);
 if at==296 {return Ok(n.stamp as u32);}
 let remaining=n.delay.get();n.delay.set(remaining.saturating_sub(1));
 Ok(if remaining>0 {u32::MAX} else {(n.stamp>>32) as u32})
}
'''+shared+wait+r'''
fn main() {
 let host=acpi_host::BootstrapHost(Cell::new(0));
 let n=RetainedBuffer {delay:Cell::new(2),reads:Cell::new(0),stamp:(1<<32)+7,fail:false};
 wait_blank_stamp(&n,&host,288,1<<32).unwrap();assert!(n.reads.get()>=6);
 let early=RetainedBuffer {delay:Cell::new(0),reads:Cell::new(0),stamp:17,fail:false};
 wait_blank_stamp(&early,&host,288,0).unwrap();
 // Zero, stale and unreadable timestamps cannot authorize resource teardown.
 for (stamp,previous,fail) in [(0,0,false),(1<<32,1<<32,false),(1<<32,(1<<32)+1,false),(2<<32,0,true)] {
  let n=RetainedBuffer {delay:Cell::new(0),reads:Cell::new(0),stamp,fail};
  assert!(wait_blank_stamp(&n,&host,288,previous).is_err());assert!(n.reads.get()>0);
 }
}
'''
parent=root/'target/nvidia-shutdown-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(dir=parent,prefix='run-'))
(out/'shutdown.rs').write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(out/'shutdown.rs'),'-o',str(out/'shutdown')],check=True)
subprocess.run([str(out/'shutdown')],check=True)
