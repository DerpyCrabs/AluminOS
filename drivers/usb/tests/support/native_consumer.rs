//! Host adapters for the exact native consumer source. MMIO remains in Model
//! on the test owner; pthread ABI execution here is not native-home evidence.
use std::sync::{Arc,Mutex,Condvar,OnceLock};
use std::sync::atomic::{AtomicU64,Ordering};
use aluminos_usb::{storage_directory::Directory,storage_service::{Client,Notify}};
static SERIAL:Mutex<()>=Mutex::new(());
static ACTIVE:OnceLock<Mutex<Option<Arc<Shared>>>>=OnceLock::new();
struct Signals {epoch:Mutex<u64>,changed:Condvar,requests:AtomicU64}
impl Signals {
    fn notify(&self){*self.epoch.lock().unwrap()+=1;self.changed.notify_all();}
    fn snapshot(&self)->u64{*self.epoch.lock().unwrap()}
    fn wait(&self,seen:u64){
        let epoch=self.epoch.lock().unwrap();
        let _=self.changed.wait_timeout_while(epoch,std::time::Duration::from_secs(2),|e|*e==seen).unwrap();
    }
}
impl Notify for Signals {
    fn request(&self){self.requests.fetch_add(1,Ordering::Release);self.notify();}
    fn completion(&self){self.notify();}
}
struct Shared {directory:Directory,signals:Arc<Signals>,clock:AtomicU64,fast:bool}
fn shared()->Arc<Shared>{ACTIVE.get().unwrap().lock().unwrap().as_ref().unwrap().clone()}
pub mod arch {pub mod runtime {
    pub fn with_local_interrupts_masked<T>(f:impl FnOnce()->T)->T{f()}
    pub fn current_cpu_index()->Option<usize>{Some(1)}
}}
pub mod host {pub trait Host {fn now_ns(&self)->u64;}}
pub mod application_runtime {
    pub struct Clock;
    impl super::host::Host for Clock {fn now_ns(&self)->u64{
        let s=super::shared();s.clock.fetch_add(if s.fast{6_000_000_000}else{1},std::sync::atomic::Ordering::Relaxed)
    }}
    pub struct Services {pub host:&'static Clock}
    pub fn services()->Option<Services>{Some(Services{host:&Clock})}
    pub fn diagnostic(_:core::fmt::Arguments<'_>)->bool{true}
    pub fn fatal(message:&str)->!{panic!("{message}")}
}
pub mod usb_storage {
    use super::*;
    use aluminos_block::{BlockDevice,Completion,Error,Geometry};
    use aluminos_usb::storage_directory::{Key,Descriptor};
    pub trait RequestWake:Send+Sync {fn request(&self);}
    pub fn list()->Vec<Descriptor>{shared().directory.list()}
    pub fn claim(key:Key)->Result<Disk,Error>{
        let s=shared();Ok(Disk{client:s.directory.claim(key)?,signals:s.signals.clone()})
    }
    pub fn wake_waiters(){shared().signals.notify();}
    pub struct Disk {client:Client,signals:Arc<Signals>}
    impl Disk {
        pub fn epoch(&self)->u64{self.signals.snapshot()}
        pub fn wait(&self,observed:u64,_:u64){self.signals.wait(observed);}
        pub fn into_client(self)->Client{self.client}
    }
    impl BlockDevice for Disk {
        fn geometry(&self)->Geometry{self.client.geometry()}
        fn queue_depth(&self)->usize{self.client.queue_depth()}
        fn max_transfer_sectors(&self)->u32{self.client.max_transfer_sectors()}
        fn supports_flush(&self)->bool{self.client.supports_flush()}
        fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{self.client.try_read(s,n)}
        fn try_write(&mut self,_:u64,_:&[u8])->Result<(),Error>{panic!("consumer wrote disk")}
        fn try_flush(&mut self)->Result<(),Error>{panic!("consumer flushed disk")}
        fn poll(&mut self)->Result<Option<Completion>,Error>{self.client.poll()}
        fn prepare_wait(&mut self)->Result<bool,Error>{self.client.prepare_wait()}
    }
}
struct Wake(Arc<Shared>);
impl usb_storage::RequestWake for Wake {fn request(&self){self.0.signals.notify();}}

#[test]fn exact_native_consumer_reads_returns_clients_and_joins_or_cancels_pending_io(){
    use crate::{Model,Controller};
    use aluminos_usb::{storage_service::Storage,storage_diagnostic::initial};
    use aluminos_block::{BlockDevice,Error};
    // Serialized because the native discovery and application services are
    // process-global. Every iteration retires its worker before replacement.
    let _serial=SERIAL.lock().unwrap();
    for mode in ["read","cancel","cancel-active","unplug","corrupt","timeout","empty"] {
        let mut model=Model::new();model.storage=true;
        for lun in 0..3 {for sector in 0..128 {for i in 0..512 {
            model.disk_data[(lun*128+sector)*512+i]=initial(sector as u64,i);
        }}}
        if mode=="corrupt" {model.disk_data[127*512+511]^=1;}
        let mut controller=Controller::initialize(model).unwrap();let mut storage=Storage::default();
        storage.refresh(&mut controller).unwrap();
        let s=Arc::new(Shared{directory:Directory::new(),signals:Arc::new(Signals{epoch:Mutex::new(0),changed:Condvar::new(),requests:AtomicU64::new(0)}),clock:AtomicU64::new(0),fast:mode=="timeout"});
        let owner=s.directory.register().unwrap();
        if mode!="empty" {for (id,lun,mut client) in storage.take_clients(){
            client.set_notifier(s.signals.clone()).unwrap();s.directory.publish(owner,id,lun,client).unwrap();
        }}
        *ACTIVE.get_or_init(||Mutex::new(None)).lock().unwrap()=Some(s.clone());
        let probe=crate::native_storage_probe::Probe::start(Arc::new(Wake(s.clone()))).unwrap();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        while s.signals.requests.load(Ordering::Acquire)==0 && !probe.done() {
            assert!(std::time::Instant::now()<deadline,"worker did not submit: {mode}");
            let epoch=s.signals.snapshot();
            if s.signals.requests.load(Ordering::Acquire)==0 && !probe.done(){s.signals.wait(epoch);}
        }
        if mode=="cancel-active" {
            controller.bus_mut().bulk_code=0;
            assert_eq!(storage.advance(&mut controller),1);
            assert!(!storage.ready());
            assert_eq!(storage.advance(&mut controller),0);
        }
        if mode.starts_with("cancel") {probe.cancel();}
        if mode=="unplug" {controller.bus_mut().unplug_bulk=true;controller.bus_mut().bulk_code=4;}
        while !probe.done() {
            assert!(std::time::Instant::now()<deadline,"worker did not finish: {mode}");
            let epoch=s.signals.snapshot();
            if !mode.starts_with("cancel") && mode!="timeout" {storage.poll(&mut controller);}
            if !probe.done() && epoch==s.signals.snapshot(){s.signals.wait(epoch);}
        }
        let result=probe.join();
        match mode {
            "read"=>{
                let mut clients=result.unwrap();assert_eq!(clients.len(),3);
                assert_eq!(s.signals.requests.load(Ordering::Acquire),48);
                assert!(s.directory.list().iter().all(|d|!d.available));
                // Ownership handoff is live after join; no channel was closed.
                clients[0].1.try_read(0,1).unwrap();assert_eq!(storage.poll(&mut controller),1);
                assert!(clients[0].1.poll().unwrap().is_some());
            },
            "empty"=>assert!(matches!(result,Err(Error::Unsupported))),
            "timeout"=>assert!(matches!(result,Err(Error::Timeout))),
            _=>assert!(matches!(result,Err(Error::Device)),"{mode}"),
        }
        if mode.starts_with("cancel") {assert_eq!(s.signals.requests.load(Ordering::Acquire),2);}
        if mode=="cancel-active" {
            assert!(storage.ready());controller.bus_mut().bulk_code=1;
            assert_eq!(storage.advance(&mut controller),1);assert!(!storage.ready());
            assert_eq!(controller.bus_mut().resets,[(15,4),(16,4)]);
        }
        controller.shutdown().unwrap();storage.close();s.directory.withdraw(owner);
        *ACTIVE.get().unwrap().lock().unwrap()=None;
    }
}
