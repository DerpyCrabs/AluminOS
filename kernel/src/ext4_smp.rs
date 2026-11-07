//! Cross-CPU clients of the ordinary ext4 channel; the device stays on CPU0.
use alloc::{boxed::Box,vec::Vec};
use core::sync::atomic::{AtomicUsize,Ordering};
use aluminos_scheduler::{Exit,JoinHandle,Scheduler,SendTask,TaskTransfer};
use crate::{acpi_host::BootstrapHost,frame_owner::Frames,thread_runtime::{ClockIrq,PageStack,ProbeTls},smp_runtime::{self,HomeService,Hooks}};
static OPEN:AtomicUsize=AtomicUsize::new(0);
static PHASE:AtomicUsize=AtomicUsize::new(0);
static JOINED:AtomicUsize=AtomicUsize::new(0);
static OPERATIONS:AtomicUsize=AtomicUsize::new(0);
struct Home { scheduler:&'static Scheduler<'static,ClockIrq<'static>>, handles:Vec<JoinHandle> }
fn service(scheduler:&'static Scheduler<'static,ClockIrq<'static>>,_:&'static Frames)->Box<dyn HomeService>{Box::new(Home{scheduler,handles:Vec::with_capacity(2)})}
impl HomeService for Home {
    fn before_run(&mut self){
        while let Some(task)=smp_runtime::homes().take().expect("ext4 home queue") {
            self.handles.push(self.scheduler.spawn_transfer(task).expect("ext4 remote spawn"));
        }
    }
    fn after_run(&mut self){
        let mut i=0;
        while i<self.handles.len(){
            match self.scheduler.try_join(&mut self.handles[i]).expect("ext4 remote join"){
                Some(Exit(0))=>{drop(self.handles.swap_remove(i));JOINED.fetch_add(1,Ordering::Release);smp_runtime::notify_home(0);},
                Some(_)=>panic!("ext4 remote client failed"),None=>i+=1,
            }
        }
    }
}
pub fn completed()->bool{JOINED.load(Ordering::Acquire)==2}
pub fn submit(channel:&'static crate::ext4_channel::Channel<'static>,frames:&'static Frames){
    use aluminos_native_services::{Access,Permissions,ComponentId,FileLockKind as K,Error as E,WritePosition,Timestamp};
    for index in 0..2usize {
        let home=index+1;
        let prepared=smp_runtime::homes().target(home).unwrap().prepare_thread().unwrap();
        let task=SendTask::new(move|thread|{
            assert_eq!(crate::arch::runtime::current_cpu_index(),Some(home));
            let file=crate::ext4_native::File::adopt(channel.open_owned(thread,"/native/soft",false).unwrap(),1,Access::ReadWrite,
                Permissions{read:true,write:true,execute:false}).unwrap();
            OPEN.fetch_add(1,Ordering::Release);
            while OPEN.load(Ordering::Acquire)!=2{thread.yield_now();}
            let identity=ComponentId::assigned(200+index as u32).unwrap();
            if index==0 {
                file.set_lock(identity,0,16,Some(K::Write)).unwrap();
                PHASE.store(1,Ordering::Release);
                while PHASE.load(Ordering::Acquire)!=2{thread.yield_now();}
                file.release_locks(identity).unwrap();
                PHASE.store(3,Ordering::Release);
            }else{
                while PHASE.load(Ordering::Acquire)!=1{thread.yield_now();}
                assert_eq!(file.set_lock(identity,0,16,Some(K::Read)),Err(E::CompareMismatch));
                assert_eq!(file.query_lock(identity,0,16,K::Read).unwrap().unwrap().owner,ComponentId::assigned(200).unwrap());
                PHASE.store(2,Ordering::Release);
                while PHASE.load(Ordering::Acquire)!=3{thread.yield_now();}
                file.set_lock(identity,0,16,Some(K::Read)).unwrap();
                file.release_locks(identity).unwrap();
            }
            let offset=1024+index*64;
            let now=Timestamp{seconds:123456789,nanos:0};
            for round in 0..16u8 {
                let bytes=[index as u8,round,0x5a,0xa5];
                assert_eq!(file.write(WritePosition::At(offset as u64),&bytes,now).unwrap().bytes,4);
                file.sync(false).unwrap();
                let mut read=[0;4];assert_eq!(file.read_at(offset as u64,&mut read).unwrap(),4);assert_eq!(read,bytes);
                OPERATIONS.fetch_add(1,Ordering::Relaxed);
            }
            let original: [u8;4]=core::array::from_fn(|n|(((offset+n)*17+3)%251) as u8);
            file.write(WritePosition::At(offset as u64),&original,now).unwrap();file.sync(false).unwrap();
            drop(file);Exit(0)
        });
        let package=TaskTransfer::new(prepared,Box::new(PageStack::allocate(frames,64).unwrap()),Box::new(ProbeTls::allocate(frames,home).unwrap()),task);
        assert!(smp_runtime::homes().submit(home,package).is_ok());
    }
}
pub fn report(out:&mut impl core::fmt::Write){
    assert!(completed());assert_eq!(OPERATIONS.load(Ordering::Acquire),32);
    writeln!(out,"AluminOS: EXT4 SMP owner=0 clients=1,2 rounds=32 lock-conflict=verified lock-handoff=verified restored=true joined=2").unwrap();
}
pub fn run(prepared:crate::arch::smp::Prepared,device:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,host:&'static BootstrapHost,frames:&'static Frames,mut console:crate::board::Console,psci:aluminos_acpi::Psci)->!{
    let hooks=Hooks{service,log:|_|{}};
    // SAFETY: boot owns unreleased MP/Host resources; no application tasks yet.
    let running=unsafe{smp_runtime::start(prepared,host,hooks)};
    smp_runtime::enter_primary(move||{
        use core::fmt::Write;
        let result=crate::ext4_guest::run(device,host,frames,&mut console);
        if let Err(error)=result{writeln!(console,"AluminOS: BLOCK FAIL {error}").ok();}
        smp_runtime::stop_joined();
        let success=result.is_ok()&&running.finish(&mut console).is_ok();
        writeln!(console,"AluminOS: TEST {}",if success{"PASS"}else{"FAIL"}).ok();
        console.drain().ok();crate::board::exit(success,psci)
    })
}
