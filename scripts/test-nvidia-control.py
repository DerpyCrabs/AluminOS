#!/usr/bin/env python3
"""Execute retained control ownership transitions from the production Rust source."""
from pathlib import Path
import subprocess
import tempfile
ROOT=Path(__file__).resolve().parents[1]
source=(ROOT/'kernel/src/nvidia_probe.rs').read_text()
control=source[source.index('struct RetainedControl {'):source.index('struct PendingPresentation {')].replace('#[cfg(not(test))]','')
demand=(ROOT/'kernel/src/nvidia_display.rs').read_text().split('#[derive(Default)]\npub struct PerformanceDemand',1)[1]
fixture=r'''
#![allow(dead_code)]
use std::cell::{Cell,RefCell};
mod aluminos_acpi {pub mod host {
    #[derive(Debug)] pub enum HostError {Denied,Invalid}
    pub trait Host {fn now_ns(&self)->u64;}
}}
mod pci_device {pub struct Device<'a>(pub &'a ());}
mod acpi_host {
    pub struct BootstrapHost(pub std::cell::Cell<u64>);
    impl super::aluminos_acpi::host::Host for BootstrapHost {fn now_ns(&self)->u64 {self.0.get()}}
}
mod nvidia_display {
    #[derive(Debug)] pub enum Error {Clock}
    #[derive(Default)] pub struct PerformanceDemand
'''+demand+r'''
}
#[path="'''+str(ROOT/'kernel/src/nvidia_gsp_init.rs')+r'''"] mod nvidia_gsp_init;
#[derive(Debug)] enum Error {Host,DisplayCaps(nvidia_display::Error),GspInit(nvidia_gsp_init::Error)}
impl From<aluminos_acpi::host::HostError> for Error {fn from(_:aluminos_acpi::host::HostError)->Self {Self::Host}}
type RetainedBuffer=();
thread_local! {static EVENTS:RefCell<Vec<&'static str>>=RefCell::new(vec![]);static FAIL:Cell<u8>=Cell::new(0);}
fn queue_submit(_: &pci_device::Device<'_>,_: &acpi_host::BootstrapHost,_:&mut (),tx:&mut u32,_:u32,_:&[u8;4096])->Result<(),Error> {
    EVENTS.with(|e|e.borrow_mut().push("submit"));*tx+=1;
    if FAIL.with(|f|f.get())==1 {Err(Error::Host)} else {Ok(())}
}
fn queue_receive(_: &pci_device::Device<'_>,host:&acpi_host::BootstrapHost,_:&mut (),_:u32,rx:&mut u32,start:u64,_:Option<&mut u32>)->Result<[u8;4096],Error> {
    assert!(host.0.get()>=start);EVENTS.with(|e|e.borrow_mut().push("receive"));
    if FAIL.with(|f|f.get())==2 {return Err(Error::Host);}
    *rx+=1;Ok([0;4096])
}
fn check_rm_reply(_: &[u8],_: &[u8;4096])->Result<(),Error> {
    if FAIL.with(|f|f.get())==3 {Err(Error::Host)} else {Ok(())}
}
'''+control+r'''
fn fresh()->RetainedControl {RetainedControl {queues:(),client:1,subdevice:2,sequence:1,tx:0,rx:0,demand:Default::default(),pending:None,failed:false}}
fn take()->Vec<&'static str> {EVENTS.with(|e|std::mem::take(&mut *e.borrow_mut()))}
fn main() {
    let device=pci_device::Device(&());let host=acpi_host::BootstrapHost(Cell::new(10));
    let mut c=fresh();c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit","receive"]);assert!(c.pending.is_none());assert_eq!(c.sequence,2);
    host.0.set(1_000_000_010);c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit"]);assert!(c.pending.is_some());assert_eq!(c.sequence,2);
    assert!(c.active(&device,&host).is_err());assert!(take().is_empty());
    host.0.set(1_016_000_010);c.finish(&device,&host).unwrap();
    assert_eq!(take(),["receive"]);assert_eq!(c.sequence,3);assert!(!c.failed);
    host.0.set(3_000_000_010);c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit","receive"]); // exact expiry requires acknowledgement
    for failure in [1,2,3] {
        let mut c=fresh();host.0.set(10);FAIL.with(|f|f.set(0));c.active(&device,&host).unwrap();take();
        host.0.set(1_000_000_010);FAIL.with(|f|f.set(failure));
        if failure==1 {assert!(c.active(&device,&host).is_err());}
        else {c.active(&device,&host).unwrap();assert!(c.finish(&device,&host).is_err());}
        assert!(c.failed);assert!(c.pending.is_some());assert_eq!(c.sequence,2);
        assert!(c.active(&device,&host).is_err());take();
        assert!(c.finish(&device,&host).is_err());assert!(take().is_empty());
    }
}
'''
parent=ROOT/'target/nvidia-control-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(dir=parent,prefix='run-'))
(out/'control.rs').write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(out/'control.rs'),'-o',str(out/'control')],check=True)
subprocess.run([str(out/'control')],check=True)
