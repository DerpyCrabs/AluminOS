use super::*;
use std::{boxed::Box,cell::Cell,rc::Rc};
const HZ:u64=1_000_000_000;
fn pair()->Pairing{Pairing{seconds:1000,nanos:7,tsc:101,flags:0,reserved:[0;9]}}
#[test]fn discovery_is_kvm_and_vendor_specific(){
 let intel=[0x756e6547,0x49656e69,0x6c65746e];let kvm=[0x4b4d564b,0x564b4d56,0x4d];
 assert_eq!(discover(intel,true,0x40000010,kvm),Ok(Conduit::Intel));
 assert_eq!(discover([0x68747541,0x69746e65,0x444d4163],true,0x40000001,kvm),Ok(Conduit::Amd));
 for (c,h,n,k) in [(intel,false,0x40000010,kvm),(intel,true,0x40000000,kvm),(intel,true,0x40000100,kvm),(intel,true,0x40000010,[0;3]),([0;3],true,0x40000010,kvm)]{assert_eq!(discover(c,h,n,k),Err(Error::Unsupported));}
}
#[test]fn decode_checks_entire_abi_and_pairing(){
 assert_eq!(core::mem::offset_of!(Pairing,tsc),16);assert_eq!(core::mem::offset_of!(Pairing,reserved),28);
 assert_eq!(decode(pair(),100,102,HZ),Ok(Sample{unix_ns:1000*HZ+7,paired_ns:101,received_ns:102}));
 for p in [Pairing{seconds:-1,..pair()},Pairing{nanos:-1,..pair()},Pairing{nanos:1_000_000_000,..pair()},Pairing{flags:1,..pair()},Pairing{reserved:[1;9],..pair()}]{assert_eq!(decode(p,100,102,HZ),Err(Error::InvalidTime));}
 for (b,a,h) in [(102,103,HZ),(99,100,HZ),(103,100,HZ),(100,102,0),(100,2*HZ,HZ)]{assert!(decode(pair(),b,a,h).is_err());}
 assert_eq!(decode(Pairing{seconds:i64::MAX,..pair()},100,102,HZ),Err(Error::Overflow));
}
#[test]fn anchor_uses_paired_origin_and_actual_fresh_time(){
 let initial=Sample{unix_ns:1000*HZ,paired_ns:7_000_000*HZ,received_ns:7_000_000*HZ+50};
 let a=Anchor::new(1000,initial).unwrap();
 for seconds in [451,601,7200] {let next=Sample{unix_ns:(1000+seconds)*HZ+42,paired_ns:initial.paired_ns+seconds*HZ,received_ns:initial.paired_ns+seconds*HZ+100};assert_eq!(a.read(next),Ok((1000+seconds,42)));}
 assert!(Anchor::new(1001,initial).is_err());assert!(Anchor::new(699,initial).is_err());assert!(Anchor::new(700,initial).is_ok());
 assert_eq!(a.read(Sample{paired_ns:initial.paired_ns-1,..initial}),Err(Error::Counter));
 assert_eq!(a.read(Sample{unix_ns:1300*HZ,paired_ns:initial.paired_ns,..initial}),Ok((1300,0)));
 assert!(a.read(Sample{unix_ns:1300*HZ+1,paired_ns:initial.paired_ns,..initial}).is_err());
 assert_eq!(a.read(Sample{unix_ns:700*HZ,paired_ns:initial.paired_ns,..initial}),Ok((700,0)));
 assert!(a.read(Sample{unix_ns:700*HZ-1,paired_ns:initial.paired_ns,..initial}).is_err());
 let b=Anchor::new(u64::MAX/HZ,Sample{unix_ns:u64::MAX,paired_ns:0,received_ns:0}).unwrap();assert_eq!(b.read(Sample{unix_ns:u64::MAX,paired_ns:1,received_ns:1}),Err(Error::Overflow));
}
#[repr(align(8))]struct Bytes([u8;64]);
struct Lease{bytes:Box<Bytes>,drops:Rc<Cell<usize>>,size:usize,gpa:u64}
impl Drop for Lease{fn drop(&mut self){self.drops.set(self.drops.get()+1)}}
unsafe impl Ram for Lease{fn address(&self)->*mut u8{self.bytes.0.as_ptr()as *mut u8}fn gpa(&self)->u64{self.gpa}fn bytes(&self)->usize{self.size}}
struct State{cpu:Cell<u32>,mask:Cell<usize>,ticks:Cell<u64>,status:Cell<i64>,partial:Cell<bool>,calls:Cell<usize>,callback:Cell<Option<fn()>>}
struct Machine{state:Rc<State>,pointer:*mut Pairing}
struct Guard(Rc<State>);impl Drop for Guard{fn drop(&mut self){self.0.mask.set(self.0.mask.get()-1)}}
unsafe impl Platform for Machine{
 type Mask=Guard;
 fn mask(&self)->Guard{self.state.mask.set(self.state.mask.get()+1);Guard(Rc::clone(&self.state))}
 fn home(&self)->u32{self.state.cpu.get()}fn frequency(&self)->u64{HZ}fn conduit(&self)->Conduit{Conduit::Intel}
 fn ticks(&self)->u64{let t=self.state.ticks.get();self.state.ticks.set(t+2);t}
 unsafe fn invoke(&self,c:Conduit,gpa:u64)->i64{assert_eq!(c,Conduit::Intel);assert_eq!(gpa,0x2000);assert!(self.state.mask.get()>0);self.state.calls.set(self.state.calls.get()+1);assert!(unsafe{core::slice::from_raw_parts(self.pointer.cast::<u8>(),64)}.iter().all(|v|*v==255));if let Some(f)=self.state.callback.get(){f()};if self.state.status.get()==0{if self.state.partial.get(){unsafe{core::ptr::write_volatile(self.pointer.cast::<i64>(),1000)}}else{unsafe{core::ptr::write_volatile(self.pointer,pair())}}}self.state.status.get()}
}
fn fixture()->(Source<Lease,Machine>,Rc<State>,Rc<Cell<usize>>){let drops=Rc::new(Cell::new(0));let lease=Lease{bytes:Box::new(Bytes([0;64])),drops:Rc::clone(&drops),size:64,gpa:0x2000};let pointer=lease.address().cast();let state=Rc::new(State{cpu:Cell::new(7),mask:Cell::new(0),ticks:Cell::new(100),status:Cell::new(0),partial:Cell::new(false),calls:Cell::new(0),callback:Cell::new(None)});let machine=Machine{state:Rc::clone(&state),pointer};(Source::new(lease,machine).unwrap(),state,drops)}
#[test]fn lease_mask_fixed_home_failures_and_poison(){
 let (source,state,drops)=fixture();assert!(source.sample().is_ok());assert_eq!(state.mask.get(),0);assert_eq!(drops.get(),0);
 for status in [-95,-1000,95] {state.ticks.set(100);state.status.set(status);assert_eq!(source.sample(),Err(Error::Hypercall(status)));assert_eq!(state.mask.get(),0);assert!(!source.busy.load(Ordering::Relaxed));}
 state.status.set(0);state.partial.set(true);state.ticks.set(100);assert!(source.sample().is_err());
 state.cpu.set(8);let calls=state.calls.get();assert_eq!(source.sample(),Err(Error::WrongCpu));assert_eq!(state.calls.get(),calls);assert_eq!(state.mask.get(),0);
 drop(source);assert_eq!(drops.get(),1);
}
std::thread_local!{static REENTER:Cell<*const Source<Lease,Machine>>=const{Cell::new(core::ptr::null())};}
fn recursive(){REENTER.with(|p|{let source=unsafe{&*p.get()};assert_eq!(source.sample(),Err(Error::Busy))})}
#[test]fn reentrancy_cannot_borrow_or_poison_active_payload(){let(source,state,_)=fixture();REENTER.with(|p|p.set(&source));state.callback.set(Some(recursive));assert!(source.sample().is_ok());assert_eq!(state.calls.get(),1);assert_eq!(state.mask.get(),0);REENTER.with(|p|p.set(core::ptr::null()));}
#[test]fn invalid_extent_rejected_before_calls_and_drop_is_affine(){for(size,gpa)in[(63,0x2000),(64,1),(64,u64::MAX-7)]{let(source,state,drops)=fixture();let Source{ram,platform,..}=source;let mut ram=ram.into_inner();ram.size=size;ram.gpa=gpa;assert!(Source::new(ram,platform).is_err());assert_eq!(drops.get(),1);assert_eq!(state.calls.get(),0)}}
struct CountAlloc;
std::thread_local!{static ALLOC:Cell<(bool,usize)>=const{Cell::new((false,0))};}
unsafe impl std::alloc::GlobalAlloc for CountAlloc{
 unsafe fn alloc(&self,l:std::alloc::Layout)->*mut u8{ALLOC.with(|s|{let(on,n)=s.get();if on{s.set((on,n+1))}});unsafe{std::alloc::System.alloc(l)}}
 unsafe fn dealloc(&self,p:*mut u8,l:std::alloc::Layout){unsafe{std::alloc::System.dealloc(p,l)}}
}
#[global_allocator]static ALLOCATOR:CountAlloc=CountAlloc;
#[test]fn reads_do_not_allocate(){let(source,state,_)=fixture();ALLOC.with(|c|c.set((true,0)));let first=source.sample();state.status.set(-95);let failed=source.sample();let n=ALLOC.with(|c|{let n=c.get().1;c.set((false,n));n});assert!(first.is_ok());assert_eq!(failed,Err(Error::Hypercall(-95)));assert_eq!(n,0);}
#[test]fn cadence_captures_first_actual_boundary_even_between_minutes(){let c=Cadence::new();assert_eq!(c.due(0),1);assert_eq!(c.due(420_000_000_000),4);assert_eq!(c.due(449_999_999_999),0);assert_eq!(c.due(450_000_000_000),2);assert_eq!(c.due(477_000_000_000),0);assert_eq!(c.due(480_000_000_000),4);let late=Cadence::new();assert_eq!(late.due(477_000_000_000),7);assert_eq!(late.due(477_000_000_001),0);}

#[test]fn per_cpu_pairing_pages_are_retained_and_reject_wrong_home(){
 let sources=Sources::<Lease,Machine,2>::new();
 let (first,a,adrops)=fixture();let(second,b,bdrops)=fixture();
 b.cpu.set(8);
 // Reconstruct on CPU8: the source's captured home is never rewritten.
 let Source{ram,platform,..}=second;
 let second=Source::new(ram.into_inner(),platform).unwrap();
 assert!(sources.sample(0,||Ok(first)).is_ok());
 assert!(sources.sample(1,||Ok(second)).is_ok());
 assert_eq!((adrops.get(),bdrops.get()),(0,0));
 a.ticks.set(100);b.ticks.set(100);
 assert!(sources.sample(0,||panic!("source must be reused")).is_ok());
 assert!(sources.sample(1,||panic!("source must be reused")).is_ok());
 a.cpu.set(8);assert_eq!(sources.sample(0,||panic!()),Err(Error::WrongCpu));
 assert_eq!(sources.sample(2,||panic!()),Err(Error::WrongCpu));
 drop(sources);assert_eq!((adrops.get(),bdrops.get()),(1,1));
}
#[test]fn per_cpu_initialization_failure_and_recursion_do_not_publish_a_source(){
 let sources=Sources::<Lease,Machine,1>::new();
 assert_eq!(sources.sample(0,||{
   assert_eq!(sources.sample(0,||panic!()),Err(Error::Busy));
   Err(Error::Unsupported)
 }),Err(Error::Unsupported));
 let (source,_,drops)=fixture();assert!(sources.sample(0,||Ok(source)).is_ok());
 drop(sources);assert_eq!(drops.get(),1);
}
