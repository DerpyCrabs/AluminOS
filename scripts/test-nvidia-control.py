#!/usr/bin/env python3
"""Execute retained control ownership transitions from the production Rust source."""
from pathlib import Path
import subprocess
import tempfile
ROOT=Path(__file__).resolve().parents[1]
source=(ROOT/'kernel/src/nvidia/nvidia_probe.rs').read_text()
control=source[source.index('struct RetainedControl {'):source.index('enum PendingPresentation {')].replace('#[cfg(not(test))]','')
demand=(ROOT/'kernel/src/nvidia/nvidia_display.rs').read_text().split('#[derive(Default)]\npub struct PerformanceDemand',1)[1]
shutdown=(ROOT/'kernel/src/nvidia/nvidia_retained_shutdown.rs').read_text()
shutdown=shutdown[shutdown.index('impl RetainedControl {'):shutdown.index('impl RetainedDisplay {')]
render=(ROOT/'kernel/src/nvidia/nvidia_retained_render.rs').read_text()
poll=render[render.index('    pub fn render_poll_scanout('):render.index('    pub fn render_pool_open(')]
# Keep the tested method only, excluding the following method's documentation.
poll=poll[:poll.rindex('\n    }')+6]
render=render[render.index('fn render_control('):render.index('    /// Native device callbacks')]
fixture=r'''
#![allow(dead_code)]
extern crate alloc;
use std::cell::{Cell,RefCell};
use aluminos_acpi::host::HostError;
mod aluminos_acpi {pub mod host {
    #[derive(Debug)] pub enum HostError {Denied,Invalid,Internal}
    pub trait Host {fn now_ns(&self)->u64;}
}}
mod ux_trace {pub fn record(_:u64,kind:u64,output:u64,frame:u64,_:u64){assert!(matches!(kind,34|39));assert_eq!((output,frame),(0,0));}}
mod pci_device {pub struct Device<'a>(pub &'a ());impl Device<'_>{pub fn bar_window(&self,_:usize,_:usize,_:usize)->Result<(),super::Error>{Ok(())}}}
struct Falcon<'a>{bar:(),host:&'a acpi_host::BootstrapHost}
mod acpi_host {
    pub struct BootstrapHost(pub std::cell::Cell<u64>);
    impl super::aluminos_acpi::host::Host for BootstrapHost {fn now_ns(&self)->u64 {self.0.get()}}
}
mod nvidia_display {
    #[derive(Debug)] pub enum Error {Clock}
    #[derive(Default)] pub struct PerformanceDemand
'''+demand+r'''
}
#[path="'''+str(ROOT/'kernel/src/nvidia/nvidia_gsp_init.rs')+r'''"] mod nvidia_gsp_init;
#[derive(Debug)] enum Error {PerformanceTimeout{tx:u32,rx:u32,elapsed_ns:u64,polls:u32},Host,DisplayCaps(nvidia_display::Error),GspInit(nvidia_gsp_init::Error)}
impl From<aluminos_acpi::host::HostError> for Error {fn from(_:aluminos_acpi::host::HostError)->Self {Self::Host}}
type RetainedBuffer=();
thread_local! {static EVENTS:RefCell<Vec<&'static str>>=RefCell::new(vec![]);static FAIL:Cell<u8>=Cell::new(0);static DELAY:Cell<u32>=Cell::new(0);}
fn queue_submit(_: &pci_device::Device<'_>,_: &acpi_host::BootstrapHost,_:&mut (),tx:&mut u32,_:u32,_:&[u8;4096])->Result<(),Error> {
    EVENTS.with(|e|e.borrow_mut().push("submit"));*tx+=1;
    if FAIL.with(|f|f.get())==1 {Err(Error::Host)} else {Ok(())}
}
fn queue_try_receive(_: &mut Falcon<'_>,_:&mut (),rx:&mut u32)->Result<Option<[u8;4096]>,Error> {
    EVENTS.with(|e|e.borrow_mut().push("receive"));
    if FAIL.with(|f|f.get())==2 {return Err(Error::Host);}
    if DELAY.with(|d|{let n=d.get();d.set(n.saturating_sub(1));n>0}) {return Ok(None);}
    *rx+=1;Ok(Some([0;4096]))
}
fn queue_exchange(device:&pci_device::Device<'_>,host:&acpi_host::BootstrapHost,queues:&mut (),tx:&mut u32,rx:&mut u32,request:&[u8;4096])->Result<[u8;4096],Error> {
    queue_submit(device,host,queues,tx,*rx,request)?;
    queue_try_receive(&mut Falcon{bar:(),host},queues,rx)?.ok_or(Error::Host)
}
fn check_rm_reply(_: &[u8],_: &[u8;4096])->Result<(),Error> {
    if FAIL.with(|f|f.get())==3 {Err(Error::Host)} else {Ok(())}
}
'''+control+shutdown+r'''
struct CopyPort<'a>{device:&'a pci_device::Device<'a>,host:&'a acpi_host::BootstrapHost}
struct Lease {id:u64,output:usize,pending:bool}
struct Render {live:bool,scanout:Vec<Lease>}
struct Output {stamp:u64}
impl Output {fn poll_commit(&mut self)->Result<bool,Error>{EVENTS.with(|e|e.borrow_mut().push("scanout"));Ok(true)}}
struct RetainedDisplay<'a>{control:RetainedControl,copy:CopyPort<'a>,render:Option<Render>,presentation:Option<()>}
fn queue_control(_: &pci_device::Device<'_>,_: &acpi_host::BootstrapHost,_:&mut (),_:&mut u32,_:&mut u32,
    sequence:&mut u32,_:u32,_:u32,_:u32,_:&[u8])->Result<Vec<u8>,Error> {
    EVENTS.with(|e|e.borrow_mut().push("control"));let result=sequence.to_le_bytes().to_vec();*sequence+=1;Ok(result)
}
impl RetainedDisplay<'_>{
 fn with_output<T>(&mut self,index:usize,f:impl FnOnce(&mut Output)->Result<T,Error>)->Result<T,Error>{assert_eq!(index,0);f(&mut Output{stamp:77})}
'''+render+poll+r'''
}

fn fresh()->RetainedControl {RetainedControl {queues:(),client:1,subdevice:2,sequence:1,tx:0,rx:0,demand:Default::default(),pending:None,failed:false}}
fn take()->Vec<&'static str> {EVENTS.with(|e|std::mem::take(&mut *e.borrow_mut()))}
fn main() {
    let device=pci_device::Device(&());let host=acpi_host::BootstrapHost(Cell::new(10));
    // A live display renewal owns the queue, but a synchronous render RPC
    // retires it and uses the next sequence without waiting for scanout.
    let mut gpu=RetainedDisplay{control:fresh(),copy:CopyPort{device:&device,host:&host},render:None,presentation:None};
    gpu.control.active(&device,&host).unwrap();take();host.0.set(1_000_000_010);
    gpu.control.active(&device,&host).unwrap();take();DELAY.with(|d|d.set(2));
    assert_eq!(gpu.render_control(2,3,&[]).unwrap(),3u32.to_le_bytes());
    assert_eq!(take(),["receive","receive","receive","control"]);
    assert_eq!(gpu.control.sequence,4);assert!(gpu.control.pending.is_none());
    host.0.set(2_000_000_010);gpu.control.active(&device,&host).unwrap();take();FAIL.with(|f|f.set(2));
    assert!(gpu.render_control(2,3,&[]).is_err());assert_eq!(take(),["receive"]);
    FAIL.with(|f|f.set(0));assert!(gpu.render_control(2,3,&[]).is_err());assert!(take().is_empty());
    host.0.set(10);
    // A completed flip retires after one renewal observation, even if firmware
    // is still processing it. The next synchronous RPC retains queue ownership.
    let mut gpu=RetainedDisplay{control:fresh(),copy:CopyPort{device:&device,host:&host},
        render:Some(Render{live:true,scanout:vec![Lease{id:9,output:0,pending:true}]}),presentation:None};
    gpu.control.active(&device,&host).unwrap();take();host.0.set(1_000_000_010);
    gpu.control.active(&device,&host).unwrap();take();DELAY.with(|d|d.set(3));
    assert_eq!(gpu.render_poll_scanout(9).unwrap(),Some(77));
    assert_eq!(take(),["scanout","receive"]);
    assert_eq!(DELAY.with(|d|d.get()),2);
    assert!(gpu.control.pending.is_some());assert!(!gpu.render.as_ref().unwrap().scanout[0].pending);
    assert!(gpu.render_poll_scanout(9).is_err());assert!(take().is_empty());
    gpu.render_control(2,3,&[]).unwrap();assert_eq!(take(),["receive","receive","receive","control"]);
    assert!(gpu.control.pending.is_none());
    host.0.set(10);
    // Teardown is serialized with renewal and permanently poisons on errors.
    for failure in 0..4 {
        let mut c=fresh();FAIL.with(|f|f.set(failure));
        let result=c.teardown_request(&device,&host,[0;4096]);
        if failure==0 {assert!(result.is_ok());assert_eq!(c.sequence,2);assert!(!c.failed);}
        else {
            assert!(result.is_err());assert_eq!(c.sequence,1);assert!(c.failed);take();
            FAIL.with(|f|f.set(0));assert!(c.teardown_request(&device,&host,[0;4096]).is_err());assert!(take().is_empty());
        }
        take();
    }
    let mut busy=fresh();assert!(!busy.begin_active(&device,&host).unwrap());take();
    assert!(busy.teardown_request(&device,&host,[0;4096]).is_err());assert!(take().is_empty());assert!(busy.pending.is_some());
    let mut exhausted=fresh();exhausted.sequence=u32::MAX;
    assert!(exhausted.teardown_request(&device,&host,[0;4096]).is_err());assert!(exhausted.failed);take();
    let mut cold=fresh();assert!(!cold.begin_active(&device,&host).unwrap());assert_eq!(take(),["submit"]);
    assert!(!cold.begin_active(&device,&host).unwrap());assert!(take().is_empty());
    DELAY.with(|d|d.set(1));assert!(!cold.poll_finish(&device,&host).unwrap());assert_eq!(take(),["receive"]);
    assert!(cold.pending.is_some());assert!(cold.poll_finish(&device,&host).unwrap());take();
    let mut c=fresh();c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit","receive"]);assert!(c.pending.is_none());assert_eq!(c.sequence,2);
    host.0.set(1_000_000_010);c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit"]);assert!(c.pending.is_some());assert_eq!(c.sequence,2);
    assert!(c.begin_active(&device,&host).unwrap());assert!(take().is_empty());
    host.0.set(1_016_000_010);c.finish(&device,&host).unwrap();
    assert_eq!(take(),["receive"]);assert_eq!(c.sequence,3);assert!(!c.failed);
    host.0.set(3_000_000_010);c.active(&device,&host).unwrap();
    assert_eq!(take(),["submit","receive"]); // exact expiry requires acknowledgement
    // Delayed renewal yields once without losing ownership or sequence.
    let mut delayed=fresh();host.0.set(10);delayed.active(&device,&host).unwrap();take();
    host.0.set(1_000_000_010);delayed.active(&device,&host).unwrap();take();DELAY.with(|d|d.set(2));
    for _ in 0..2 {
        assert!(!delayed.poll_finish(&device,&host).unwrap());assert_eq!(take(),["receive"]);
        assert_eq!(delayed.sequence,2);assert!(!delayed.failed);assert!(delayed.pending.is_some());
        assert!(delayed.begin_active(&device,&host).unwrap());assert!(take().is_empty());
    }
    assert!(delayed.poll_finish(&device,&host).unwrap());assert_eq!(take(),["receive"]);assert_eq!(delayed.sequence,3);
    assert!(delayed.poll_finish(&device,&host).unwrap());assert!(take().is_empty());
    // A second output cannot extend an expired lease merely by sharing renewal.
    let mut expired=fresh();host.0.set(10);expired.active(&device,&host).unwrap();take();
    host.0.set(1_000_000_010);assert!(expired.begin_active(&device,&host).unwrap());take();
    host.0.set(2_000_000_010);assert!(!expired.begin_active(&device,&host).unwrap());assert!(take().is_empty());
    assert!(expired.poll_finish(&device,&host).unwrap());assert_eq!(take(),["receive"]);
    for fault in 0..3 {
        let mut c=fresh();host.0.set(10);c.active(&device,&host).unwrap();take();
        host.0.set(1_000_000_010);c.active(&device,&host).unwrap();take();
        match fault {0=>host.0.set(1_000_000_009),1=>host.0.set(6_000_000_010),_=>c.pending.as_mut().unwrap().polls=10_000_000}
        assert!(c.poll_finish(&device,&host).is_err());assert!(c.failed);assert!(c.pending.is_some());
        assert_eq!(c.sequence,2);assert!(take().is_empty());
    }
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
