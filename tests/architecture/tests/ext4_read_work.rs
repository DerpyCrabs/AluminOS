//! Source-inclusion tests of production work(), with scripted I/O only.
//! These tests make no scheduling, SMP admission or owner concurrency claim.
extern crate alloc;
extern crate self as aluminos_scheduler;
extern crate self as aluminos_acpi;
use std::sync::Mutex;
pub struct WaitToken;
impl WaitToken {pub fn new()->Result<Self,()>{Ok(Self)}}
pub trait Thread {
    fn wait(&self,_:&WaitToken,_:Option<u64>,_:&mut dyn FnMut()->bool) {panic!("work test unexpectedly waited");}
    fn wake(&self,_:&WaitToken,_:bool)->usize{0}
}
pub struct MockThread;
impl Thread for MockThread {}
static THREAD:MockThread=MockThread;
pub mod home {
    #[derive(Clone,Copy)] pub enum Access {Homes(&'static Homes),Local}
    pub struct Homes;
    impl Homes {pub fn cpu_count(&self)->usize{2}}
    impl Access {pub fn current(&self)->Result<&'static crate::MockThread,()>{Ok(&crate::THREAD)}}
}
pub mod host {pub trait Host {fn now_ns(&self)->u64;}}
pub struct Host;
impl host::Host for Host {fn now_ns(&self)->u64{0}}
pub mod application_runtime {
    pub struct Services {pub host:&'static crate::Host}
    pub fn services()->Option<&'static Services>{static S:Services=Services{host:&crate::Host};Some(&S)}
    pub fn diagnostic(_:core::fmt::Arguments<'_>)->bool{true}
    pub fn fatal(reason:&str)->!{panic!("unexpected fatal: {reason}")}
}
pub mod personality_backend {pub type NativeSchedulerAccess=crate::home::Access;}
pub mod arch {pub mod runtime {pub fn current_cpu_index()->Option<usize>{Some(1)}}}
pub mod ext4_channel {
    use super::*;
    #[derive(Clone,Copy,Default)] pub struct Script {pub open_error:bool,pub short:usize,pub corrupt:bool,pub read_error:bool,pub close_error:bool}
    #[derive(Default)] pub struct Calls {pub script:Script,pub opened:usize,pub closed:usize,pub offsets:Vec<u64>}
    pub struct Channel<'a>{pub calls:Mutex<Calls>,pub marker:core::marker::PhantomData<&'a ()>}
    impl Channel<'_> {
        pub fn open(&self,_:&dyn Thread,path:&str,directory:bool)->Result<u64,()> {
            assert_eq!(path,crate::ext4_read_contract::PATH);assert!(!directory);
            let mut c=self.calls.lock().unwrap();c.opened+=1;if c.script.open_error{Err(())}else{Ok(42)}
        }
        pub fn read_at(&self,_:&dyn Thread,file:u64,offset:u64,out:&mut[u8])->Result<usize,()> {
            assert_eq!(file,42);let mut c=self.calls.lock().unwrap();c.offsets.push(offset);
            if c.script.read_error{return Err(());}
            let count=(crate::ext4_read_contract::LENGTH-offset as usize).min(out.len()).min(if c.script.short==0{usize::MAX}else{c.script.short});
            for (i,byte) in out[..count].iter_mut().enumerate(){*byte=crate::ext4_read_contract::pattern(offset as usize+i);}
            if c.script.corrupt && count>0 {out[0]^=1;}
            Ok(count)
        }
        pub fn close(&self,_:&dyn Thread,file:u64)->Result<(),()> {assert_eq!(file,42);let mut c=self.calls.lock().unwrap();c.closed+=1;if c.script.close_error{Err(())}else{Ok(())}}
    }
    pub struct Mask;
    impl Mask {pub fn new(_:&crate::Host)->Self{Self}}
}
#[path="../../../kernel/src/ext4_read_contract.rs"] mod ext4_read_contract;
#[path="../../../kernel/src/ext4_read_diagnostic.rs"] mod production;

fn exercise(script:ext4_channel::Script,cancel:bool)->(usize,ext4_channel::Calls) {
    // Bounded host fixtures retain the same static capability lifetime as boot.
    let channel=Box::leak(Box::new(ext4_channel::Channel{calls:Mutex::new(ext4_channel::Calls{script,..Default::default()}),marker:core::marker::PhantomData}));
    let clients=Box::leak(Box::new(home::Access::Local));
    let result=production::exercise_work(production::Binding{channel,clients},cancel);
    let calls=std::mem::take(&mut *channel.calls.lock().unwrap());
    (result,calls)
}
#[test] fn reads_complete_data_eof_and_independent_unaligned_range(){
    let (result,calls)=exercise(Default::default(),false);assert_eq!(result,0);assert_eq!(calls.opened,1);assert_eq!(calls.closed,1);
    assert_eq!(calls.offsets.iter().filter(|&&o|o==ext4_read_contract::LENGTH as u64).count(),4);
    assert_eq!(calls.offsets.iter().filter(|&&o|o==8190).count(),4);
    assert_eq!(calls.offsets.iter().filter(|&&o|o==0).count(),4);
}
#[test] fn short_reads_retry_at_exact_independent_offsets(){let(result,calls)=exercise(ext4_channel::Script{short:997,..Default::default()},false);assert_eq!(result,0);assert_eq!(&calls.offsets[..3],&[0,997,1994]);assert_eq!(calls.closed,1);}
#[test] fn failed_open_never_reads_or_closes(){let(result,calls)=exercise(ext4_channel::Script{open_error:true,..Default::default()},false);assert_eq!(result,2);assert_eq!(calls.opened,1);assert_eq!(calls.closed,0);assert!(calls.offsets.is_empty());}
#[test] fn corruption_and_read_error_each_close_once(){for script in [ext4_channel::Script{corrupt:true,..Default::default()},ext4_channel::Script{read_error:true,..Default::default()}]{let(result,calls)=exercise(script,false);assert_eq!(result,3);assert_eq!(calls.offsets,vec![0]);assert_eq!(calls.closed,1);}}
#[test] fn cancelled_worker_closes_without_reading(){let(result,calls)=exercise(Default::default(),true);assert_eq!(result,3);assert!(calls.offsets.is_empty());assert_eq!(calls.closed,1);}
#[test] fn close_failure_is_not_success(){let(result,calls)=exercise(ext4_channel::Script{close_error:true,..Default::default()},false);assert_eq!(result,3);assert_eq!(calls.closed,1);}
