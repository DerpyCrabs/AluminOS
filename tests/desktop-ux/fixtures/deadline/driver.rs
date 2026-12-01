use std::{cell::{Cell,RefCell},rc::Rc};
#[derive(Debug,PartialEq)] enum Error {Clock(()),Interrupt(())}
use std::sync::atomic::{AtomicU64, Ordering};
static IDLE_GENERATION: AtomicU64 = AtomicU64::new(0);
thread_local! {static IF:Cell<bool>=const{Cell::new(true)};}
struct LocalMask(bool);
impl LocalMask {fn new()->Self{Self(IF.replace(false))}}
impl Drop for LocalMask {fn drop(&mut self){IF.set(self.0)}}
#[derive(Default)] struct Device {masked:bool,armed:bool,pending:bool,fail_arm:bool,fail_unmask:bool}
struct Clock(Rc<RefCell<Device>>);
impl Clock {
 fn cancel(&mut self){self.0.borrow_mut().armed=false;}
 fn arm_deadline(&mut self,deadline:u64)->Result<(),()> {
  assert!(!IF.get(),"programming must preserve local exclusion");
  let mut d=self.0.borrow_mut();d.armed=true;
  if d.fail_arm{return Err(());}
  if deadline==0 {d.armed=false;if !d.masked{d.pending=true;}}
  Ok(())
 }
}
struct Controller(Rc<RefCell<Device>>);
impl Controller {
 fn mask(&mut self,_:&())->Result<(),()>{self.0.borrow_mut().masked=true;Ok(())}
 fn unmask(&mut self,_:&())->Result<(),()> {
  let mut d=self.0.borrow_mut();if d.fail_unmask{return Err(());}
  d.masked=false;Ok(())
 }
}
struct Prepared {clock:Clock,controller:Controller,_timer_irq:()}
struct Runtime {prepared:Prepared}
impl Runtime {fn check(&self)->Result<(),Error>{Ok(())}}
include!("method.rs");
fn main(){
 for (fail_arm,fail_unmask) in [(false,false),(true,false),(false,true)] {
  let d=Rc::new(RefCell::new(Device{masked:true,fail_arm,fail_unmask,..Default::default()}));
  let mut runtime=Runtime{prepared:Prepared{clock:Clock(d.clone()),controller:Controller(d.clone()),_timer_irq:()}};
  IDLE_GENERATION.store(1, Ordering::Release);
  let result=runtime.arm_timer(0);
  assert_eq!(IDLE_GENERATION.load(Ordering::Acquire), 0);
  assert!(IF.get(),"caller's interrupt state must be restored");
  let d=d.borrow();
  if fail_arm || fail_unmask {assert!(result.is_err());assert!(!d.armed);assert!(d.masked);}
  else {assert_eq!(result,Ok(()));assert!(d.pending,"an expired deadline must still wake the CPU");}
 }
}
