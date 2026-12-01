#!/usr/bin/env python3
"""Execute retained CE interrupt routing against ordered register/MSI ports."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
s=(root/'kernel/src/nvidia/nvidia_probe.rs').read_text()
a=s.index('struct RetainedOutputIrq {')
code=s[a:s.index('#[cfg(not(test))]\nstruct RetainedCopy {',a)].replace('#[cfg(not(test))]','')
fixture=r'''
#![allow(dead_code)]
use std::{cell::RefCell,marker::PhantomData};
thread_local!{static WRITES:RefCell<Vec<(usize,u32)>>=RefCell::new(vec![]);}
fn note(a:usize,v:u32){WRITES.with(|w|w.borrow_mut().push((a,v)));}
mod browser_guest {pub fn native_failure(_:std::fmt::Arguments) {}}
mod aluminos_acpi {pub mod host {#[derive(Debug)] pub enum HostError{Invalid}}}
#[derive(Debug)] struct Error;
impl From<aluminos_acpi::host::HostError> for Error{fn from(_:aluminos_acpi::host::HostError)->Self{Self}}
mod dma {pub struct Domain<'a,'b>(pub std::marker::PhantomData<(&'a (),&'b ())>);}
mod pci_device {
 pub struct Binding;impl Binding{pub fn count(&self)->u64{1}}
 pub struct MsiRoute{pub binding:Binding}
 pub struct Device<'a>(pub std::marker::PhantomData<&'a ()>);
 pub struct Regs(usize);
 impl Regs {
  pub fn read32(&self,a:usize)->Result<u32,super::Error>{Ok(if self.0==0x611000 {0b1010} else {a as u32})}
  pub fn write32(&mut self,a:usize,v:u32)->Result<(),super::Error>{super::note(if self.0==0x611000 {self.0+a} else {a},v);Ok(())}
 }
 impl Device<'_>{
  pub fn bar_window(&self,bar:usize,offset:usize,bytes:usize)->Result<Regs,super::Error>{assert_eq!((bar,bytes),(0,4096));assert!([0xb81000,0x611000].contains(&offset));Ok(Regs(offset))}
  pub fn enable_msi(&self,_:&super::dma::Domain<'_,'_>)->Result<MsiRoute,super::Error>{super::note(0xbeef,1);Ok(MsiRoute{binding:Binding})}
 }
}
'''+code+r'''
fn main(){
 let d=pci_device::Device(PhantomData);let domain=dma::Domain(PhantomData);
 for vector in [0,31,32,63,64,127,128,255] {
  WRITES.with(|w|w.borrow_mut().clear());
  let bank=vector as usize/32;let bit=1u32<<(vector%32);
  let display_vector=(vector+65)%256;let db=display_vector as usize/32;let dbit=1<<(display_vector%32);
  let mut irq=RetainedOutputIrq::prepare(&d,&domain,vector,display_vector).unwrap();
  assert_eq!(irq.vector,vector);assert_eq!(irq._saved_top,0x608);
  assert_eq!(irq._saved_leaf,std::array::from_fn(|i|(0x200+i*4) as u32));
  let mut expected=vec![(0x610,u32::MAX)];
  for i in 0..8 {expected.push((0x400+i*4,u32::MAX));}
  expected.extend([(bank*4,bit),(0x200+bank*4,bit),(db*4,dbit),(0x200+db*4,dbit),
   (0xbeef,1),(0x608,(1<<(vector/64))|(1<<(display_vector/64)))]);
  WRITES.with(|w|assert_eq!(*w.borrow(),expected));
  let render=(vector+129)%256;let rb=render as usize/32;let rbit=1u32<<(render%32);
  WRITES.with(|w|w.borrow_mut().clear());irq.enable_render(&d,render).unwrap();
  WRITES.with(|w|assert_eq!(*w.borrow(),[(rb*4,rbit),(0x200+rb*4,rbit),(0x608,0x608|(1<<(render/64)))]));
  assert_eq!(irq.render_vector,Some(render));
  WRITES.with(|w|w.borrow_mut().clear());assert!(irq.enable_render(&d,render).is_err());
  WRITES.with(|w|assert!(w.borrow().is_empty()));
  irq.acknowledge_render(&d).unwrap();
  WRITES.with(|w|assert_eq!(*w.borrow(),if (rb*4) as u32&rbit!=0 {vec![(rb*4,rbit)]} else {vec![]}));
  WRITES.with(|w|w.borrow_mut().clear());irq.acknowledge(&d).unwrap();
  assert!(irq.logged);WRITES.with(|w|assert_eq!(*w.borrow(),[(bank*4,bit)]));
  WRITES.with(|w|w.borrow_mut().clear());irq.acknowledge_display(&d,0).unwrap();
  assert!(!irq.display_logged);WRITES.with(|w|assert!(w.borrow().is_empty()));
  irq.acknowledge_display(&d,3).unwrap();assert!(irq.display_logged);
  WRITES.with(|w|assert_eq!(*w.borrow(),[(0x611858,8),(db*4,dbit)]));
  WRITES.with(|w|w.borrow_mut().clear());assert!(irq.acknowledge_display(&d,32).is_err());
  WRITES.with(|w|assert!(w.borrow().is_empty()));
 }
 for (ce,display) in [(256,0),(0,256),(7,7)] {
  WRITES.with(|w|w.borrow_mut().clear());assert!(RetainedOutputIrq::prepare(&d,&domain,ce,display).is_err());
  WRITES.with(|w|assert!(w.borrow().is_empty()));
 }
}
'''
parent=root/'target/nvidia-copy-irq-tests';parent.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(prefix='run-',dir=parent));src=out/'irq.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'irq')],check=True)
subprocess.run([str(out/'irq')],check=True,cwd=out)

s=(root/'kernel/src/browser_smp.rs').read_text()
a=s.index('                if let Some((target,source))=input.display {',s.index('    fn before_run'))
end=a+s[a:].index('{')+1;depth=1
while depth:
    depth+=(s[end]=='{')-(s[end]=='}');end+=1
block=s[a:end]
fixture=r'''
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
static EPOCH:AtomicU64=AtomicU64::new(0);
static RACE:AtomicBool=AtomicBool::new(false);
static WAKES:AtomicU64=AtomicU64::new(0);
#[derive(Clone,Copy)]struct Observation(u64);
impl Observation{fn is_current(&self)->bool{EPOCH.load(Ordering::Acquire)==self.0}}
#[derive(Clone,Copy)]struct Source;
impl Source{fn observe(self)->Observation{
 let observed=EPOCH.load(Ordering::Acquire);
 if RACE.swap(false,Ordering::Relaxed){EPOCH.fetch_add(1,Ordering::Release);}
 Observation(observed)
}}
struct Owner;impl Owner{fn notify_compositor(&self){WAKES.fetch_add(1,Ordering::Relaxed);}}
struct Input{display:Option<(usize,Source)>,owner:Owner}
struct Service{display_seen:Option<Observation>}
impl Service {fn poll(&mut self,input:&Input,home:usize){
'''+block+r'''
}}
fn main(){
 let input=Input{display:Some((0,Source)),owner:Owner};let mut s=Service{display_seen:None};
 s.poll(&input,1);assert_eq!(WAKES.load(Ordering::Relaxed),0);
 s.poll(&input,0);assert_eq!(WAKES.load(Ordering::Relaxed),1);
 s.poll(&input,0);assert_eq!(WAKES.load(Ordering::Relaxed),1);
 EPOCH.fetch_add(1,Ordering::Release);s.poll(&input,0);assert_eq!(WAKES.load(Ordering::Relaxed),2);
 RACE.store(true,Ordering::Relaxed);s.poll(&input,0);
 assert!(!s.display_seen.unwrap().is_current());
 s.poll(&input,0);assert!(s.display_seen.unwrap().is_current());assert_eq!(WAKES.load(Ordering::Relaxed),4);
}
'''
src=out/'wake.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'wake')],check=True)
subprocess.run([str(out/'wake')],check=True,cwd=out)
