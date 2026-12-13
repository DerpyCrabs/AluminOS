#!/usr/bin/env python3
"""Exercise the actual kernel notification owner with host IRQ/scheduler adapters."""
from pathlib import Path
import subprocess,tempfile
root=Path(__file__).resolve().parents[1]
code=r'''
extern crate alloc;
extern crate self as aluminos_platform;
extern crate self as aluminos_scheduler;
extern crate self as spin;
use std::sync::atomic::{AtomicU64,AtomicUsize,Ordering};
pub struct Mutex<T>(std::sync::Mutex<T>);
impl<T> Mutex<T>{pub const fn new(v:T)->Self{Self(std::sync::Mutex::new(v))}pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}pub fn try_lock(&self)->Option<std::sync::MutexGuard<'_,T>>{self.0.try_lock().ok()}}
pub const IRQ_OBSERVATION_CAPACITY:usize=64;
static IRQS:[AtomicU64;2]=[const{AtomicU64::new(0)};2];
#[derive(Clone,Copy)]pub struct IrqSource(usize);
#[derive(Clone,Copy)]pub struct IrqObservation(usize,u64);
impl IrqSource{pub fn observe(self)->IrqObservation{IrqObservation(self.0,IRQS[self.0].load(Ordering::Acquire))}}
impl IrqObservation{pub fn is_current(&self)->bool{self.1==IRQS[self.0].load(Ordering::Acquire)}}
#[derive(Default)]pub struct IrqObservations{entries:Vec<IrqObservation>}
impl IrqObservations{pub fn add(&mut self,v:IrqObservation)->bool{if self.entries.iter().any(|e|e.0==v.0){return false}self.entries.push(v);true}pub fn is_current(&self)->bool{self.entries.iter().all(|e|e.is_current())}}
pub struct WaitToken{lock:std::sync::Mutex<()>,changed:std::sync::Condvar}
impl WaitToken{pub fn new()->Result<Self,()>{Ok(Self{lock:std::sync::Mutex::new(()),changed:std::sync::Condvar::new()})}}
static PARKED:AtomicUsize=AtomicUsize::new(0);
pub trait Thread{fn wake(&self,t:&WaitToken,all:bool)->usize;fn wait(&self,t:&WaitToken,d:Option<u64>,unchanged:&mut dyn FnMut()->bool);}
pub struct Scheduler;
impl Thread for Scheduler{
 fn wake(&self,t:&WaitToken,_:bool)->usize{let _g=t.lock.lock().unwrap();t.changed.notify_all();1}
 fn wait(&self,t:&WaitToken,_:Option<u64>,unchanged:&mut dyn FnMut()->bool){let mut g=t.lock.lock().unwrap();let end=std::time::Instant::now()+std::time::Duration::from_secs(2);while unchanged(){PARKED.fetch_add(1,Ordering::Release);let (next,_)=t.changed.wait_timeout(g,std::time::Duration::from_millis(10)).unwrap();g=next;assert!(std::time::Instant::now()<end,"lost notification");}}
}
pub struct Homes;impl Homes{pub fn current(&self)->Result<&'static Scheduler,()>{Ok(&Scheduler)}pub fn cpu_count(&self)->usize{4}}
mod smp_runtime{pub fn homes()->&'static super::Homes{&super::Homes}pub fn admitted()->bool{true}pub fn notify_home(_:usize){}}
mod arch{pub mod runtime{pub fn with_local_interrupts_masked<T>(f:impl FnOnce()->T)->T{f()}}}
'''
code+='\n#[path='+repr(str(root/'kernel/src/completion_event.rs')).replace("'",'"')+'] mod completion_event;\n'
code+=r'''
#[test]fn owned_irq_notification_lifecycle(){
 use completion_event::*;
 let r=Registration::new(0,IrqSource(0)).unwrap();let e=r.event();
 let irq=r.interrupt_event();let irq_before=irq.snapshot();
 e.notify();assert_eq!(irq.snapshot(),irq_before);
 let before=e.snapshot();
 let observed=observations(0);IRQS[0].fetch_add(1,Ordering::Release);assert!(!observed.is_current());
 service(1);assert_eq!(e.snapshot(),before);service(0);assert_ne!(e.snapshot(),before);
 assert_ne!(irq.snapshot(),irq_before);
 let delivered=e.snapshot();service(0);assert_eq!(e.snapshot(),delivered);
 // Completion arrives between receipt check and waiter registration: no park.
 let parks=PARKED.load(Ordering::Acquire);e.wait(before,u64::MAX);assert_eq!(PARKED.load(Ordering::Acquire),parks);
 // An actually parked waiter receives the foreground IRQ notification.
 let c=e.clone();let t=std::thread::spawn(move||c.wait(delivered,u64::MAX));
 while PARKED.load(Ordering::Acquire)==parks{std::thread::yield_now();}
 IRQS[0].fetch_add(1,Ordering::Release);service(0);t.join().unwrap();
 // A second event can share the same IRQ without replacing the first.
 let shared=Registration::new(0,IrqSource(0)).unwrap();let e2=shared.event();let n=e2.snapshot();
 IRQS[0].fetch_add(1,Ordering::Release);service(0);assert_ne!(e2.snapshot(),n);
 // Registration closure wakes retained waiters and removes the IRQ producer.
 let at=e.snapshot();let parks=PARKED.load(Ordering::Acquire);let c=e.clone();
 let t=std::thread::spawn(move||c.wait(at,u64::MAX));
 while PARKED.load(Ordering::Acquire)==parks{std::thread::yield_now();}
 let irq_at=irq.snapshot();let irq_parks=PARKED.load(Ordering::Acquire);let irq_waiter=irq.clone();
 let ti=std::thread::spawn(move||irq_waiter.wait(irq_at,u64::MAX));
 while PARKED.load(Ordering::Acquire)==irq_parks{std::thread::yield_now();}
 drop(r);t.join().unwrap();ti.join().unwrap();assert_ne!(irq.snapshot(),irq_at);
 let closed=e.snapshot();IRQS[0].fetch_add(1,Ordering::Release);service(0);assert_eq!(e.snapshot(),closed);
 e.wait(closed,u64::MAX);drop(shared);assert!(observations(0).is_current());
 // Capacity and release are explicit; no unbounded IRQ work allocation.
 let mut all=Vec::new();for _ in 0..64{all.push(Registration::new(0,IrqSource(1)).unwrap());}
 IRQS[1].fetch_add(1,Ordering::Release);service(0);
 assert!(all.iter().all(|r|r.event().snapshot()==1));
 assert!(Registration::new(0,IrqSource(1)).is_none());all.pop();assert!(Registration::new(0,IrqSource(1)).is_some());
 assert!(Registration::new(4,IrqSource(0)).is_none());
}
'''
code+=r'''
#[test]fn software_requests_and_irq_share_the_retained_event(){
 use completion_event::*;
 let e=Event::new().unwrap();let before=e.snapshot();e.notify();
 let r=Registration::with_event(0,IrqSource(0),e.clone()).unwrap();
 assert_eq!(r.event().snapshot(),before+1);
 let parks=PARKED.load(Ordering::Acquire);e.wait(before,u64::MAX);
 assert_eq!(PARKED.load(Ordering::Acquire),parks);
 let at=e.snapshot();let c=e.clone();let t=std::thread::spawn(move||c.wait(at,u64::MAX));
 while PARKED.load(Ordering::Acquire)==parks{std::thread::yield_now();}
 e.notify();t.join().unwrap(); // A new client request wakes the same owner.
 let at=e.snapshot();IRQS[0].fetch_add(1,Ordering::Release);service(0);
 assert_ne!(e.snapshot(),at);e.wait(at,u64::MAX);drop(r);
}
'''
abi=(root/'kernel/src/completion_event_abi.rs').read_text()
abi='\n'.join(line for line in abi.splitlines() if not line.startswith('//!'))
code+='\nmod completion_event_abi {\n'+abi+r'''
#[test]fn c_lease_retains_independent_event_through_close(){
 let registration=crate::completion_event::Registration::new(0,crate::IrqSource(1)).unwrap();
 let event=registration.event();let handle=Handle::new(event.clone());
 assert_eq!(Arc::strong_count(&event),3);
 unsafe {
  let ops=&*handle.ops;(ops.retain)(handle.owner);assert_eq!(Arc::strong_count(&event),4);
  (ops.release)(handle.owner);let before=(ops.snapshot)(handle.owner);
  (ops.notify)(handle.owner);assert_ne!((ops.snapshot)(handle.owner),before);
  drop(registration);let closed=(ops.snapshot)(handle.owner);
  (ops.wait)(handle.owner,closed,u64::MAX);
  (ops.release)(handle.owner);assert_eq!(Arc::strong_count(&event),1);
 }
 assert_eq!(core::mem::size_of::<Handle>(),2*core::mem::size_of::<usize>());
 assert_eq!(core::mem::size_of::<Operations>(),5*core::mem::size_of::<usize>());
}
}
'''
out=root/'target/completion-event-tests';out.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(dir=out) as d:
 p=Path(d);(p/'test.rs').write_text(code)
 subprocess.run(['rustc','--edition=2024','--test',str(p/'test.rs'),'-o',str(p/'test')],check=True)
 subprocess.run([str(p/'test'),'--test-threads=1'],check=True)
