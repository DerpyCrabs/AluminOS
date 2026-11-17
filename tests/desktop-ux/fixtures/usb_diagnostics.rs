extern crate alloc;
extern crate self as aluminos_usb;
use std::sync::Mutex;
static RECORDS:Mutex<Vec<String>>=Mutex::new(Vec::new());
fn record(args:core::fmt::Arguments<'_>){RECORDS.lock().unwrap().push(args.to_string());}
struct Mask;impl Mask{fn new(_:())->Self{Self}}
pub mod storage_diagnostic {
    #[derive(Debug)]pub struct Failure;
    pub struct Run {pub fail:bool,pub calls:usize}
    impl Run {
        fn step(&mut self)->Result<(),Failure>{self.calls+=1;if self.fail{Err(Failure)}else{Ok(())}}
        pub fn timeout_probe(&mut self)->Result<bool,Failure>{self.step().map(|_|true)}
        pub fn retired(&mut self)->Result<(),Failure>{self.step()}
        pub fn write_watch(&mut self)->Result<(),Failure>{self.step()}
        pub fn watch(&mut self)->Result<(),Failure>{self.step()}
        pub fn start(clients:Vec<u8>)->Result<Self,Failure>{if clients==[1]{Ok(Self{fail:false,calls:0})}else{Err(Failure)}}
        pub fn saved(clients:Vec<u8>)->Result<Self,Failure>{Self::start(clients)}
    }
}
struct NativeUsb {host:(),diagnostic:Option<storage_diagnostic::Run>,clients:Vec<u8>,watching:bool,writing:bool,recovering:bool,reconnecting:bool}
impl NativeUsb {
    fn new()->Self{Self{host:(),diagnostic:None,clients:vec![],watching:false,writing:false,recovering:false,reconnecting:false}}
    fn take_storage(&mut self)->Vec<u8>{std::mem::take(&mut self.clients)}
    // NATIVE_METHODS
}
#[test]fn commands_target_only_retained_diagnostic_even_after_disk_disappears(){
    let mut keyboard=NativeUsb::new();let mut disk=NativeUsb::new();disk.clients=vec![1];
    for owner in [&mut keyboard,&mut disk]{owner.storage_diagnostic();}
    assert!(keyboard.diagnostic.is_none());assert!(disk.diagnostic.is_some());
    for command in [NativeUsb::storage_timeout_probe,NativeUsb::storage_watch,NativeUsb::storage_write_watch,NativeUsb::storage_reconnect]{
        RECORDS.lock().unwrap().clear();
        // No selected run on keyboard. A malformed unrelated candidate must
        // not be consumed by commands meant for an existing disk run.
        keyboard.clients=vec![2];command(&mut keyboard);
        assert!(RECORDS.lock().unwrap().is_empty());assert_eq!(keyboard.clients,vec![2]);
        assert!(!keyboard.watching&&!keyboard.writing&&!keyboard.recovering&&!keyboard.reconnecting);
        disk.watching=false;disk.clients=vec![1];command(&mut disk);
        assert_eq!(RECORDS.lock().unwrap().len(),1);assert!(RECORDS.lock().unwrap()[0].contains("started"));
        // Disappearance does not erase diagnostic identity: errors must still
        // be reported by its owner rather than silently treating it as empty.
        disk.watching=false;disk.clients.clear();disk.diagnostic.as_mut().unwrap().fail=true;
        RECORDS.lock().unwrap().clear();command(&mut disk);
        assert_eq!(RECORDS.lock().unwrap().len(),1);assert!(RECORDS.lock().unwrap()[0].contains("rejected"));
        disk.diagnostic.as_mut().unwrap().fail=false;
    }
    RECORDS.lock().unwrap().clear();keyboard.storage_diagnostic();
    assert!(RECORDS.lock().unwrap()[0].contains("result=FAIL"));
}
