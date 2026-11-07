//! Extracted methods run over inert fixture state: no hardware Host/Frames capability.
extern crate aluminos_native_services as native;
extern crate self as aluminos_network;
use native::*;
use std::{mem::ManuallyDrop,sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,AtomicU64,Ordering}}};
pub struct Config {pub address:[u8;4],pub prefix_len:u8,pub gateway:Option<[u8;4]>,pub random_seed:u64,pub connect_timeout_ms:u64}
pub struct Endpoint {pub address:[u8;4],pub port:u16}
mod board {pub mod network {include!(concat!(env!("CLOCK_FIXTURE"),"/clock.inc"));}}
struct SampleTime(AtomicU64);
impl SampleTime {fn now_ns(&self)->u64 {self.0.load(Ordering::Relaxed)}}
struct Services {clock:board::network::Clock,host:SampleTime}
static SERVICES:OnceLock<Services>=OnceLock::new();
static CONTEXT:AtomicBool=AtomicBool::new(true);
fn services()->Option<&'static Services>{SERVICES.get()}
fn context_ok()->bool{CONTEXT.load(Ordering::Relaxed)}
include!(concat!(env!("CLOCK_FIXTURE"),"/wall.inc"));
include!(concat!(env!("CLOCK_FIXTURE"),"/valid-time.inc"));
include!(concat!(env!("CLOCK_FIXTURE"),"/errno.inc"));
struct IrqMask;
impl IrqMask {fn new(_:())->Self{Self}}
#[derive(Default)] struct Store {resolves:usize,opens:usize}
impl Store {
 fn resolve(&mut self,_:&str,bytes:&[u8])->Result<String>{self.resolves+=1;Ok(std::str::from_utf8(bytes).unwrap().into())}
 fn open(&mut self,p:&str,_:OpenOptions,_:Timestamp)->Result<usize>{self.opens+=1;if p=="/res/themes/Default.ini"{Ok(7)}else{Err(Error::Missing)}}
}
struct Hooks {wall:fn()->Result<Timestamp>}
struct Backend {host:(),files:Arc<Mutex<Store>>,hooks:Hooks}
enum Resource {File(usize)}
struct OwnedFile {host:(),store:ManuallyDrop<Arc<Mutex<Store>>>,resource:Resource,access:Access}
impl Drop for OwnedFile {fn drop(&mut self){unsafe {ManuallyDrop::drop(&mut self.store)}}}
impl Backend {
 fn check(&self){}
 fn with_files<T>(&self,f:impl FnOnce(&mut Store)->Result<T>)->Result<T>{f(&mut self.files.lock().unwrap())}
 include!(concat!(env!("CLOCK_FIXTURE"),"/methods.inc"));
}
fn main(){
 let case=std::env::args().nth(1).unwrap();let now=match case.as_str(){"boundary"=>450_000_000_000,"after"|"missing-after"=>450_000_000_001,"observed"|"denied"=>477_965_435_017,_=>449_999_999_999};
 assert!(board::network::Clock::new(1000,450_000_000_001).is_none());
 let clock=board::network::Clock::new(1000,1).unwrap();assert!(SERVICES.set(Services{clock,host:SampleTime(AtomicU64::new(now))}).is_ok());
 if case=="denied"{CONTEXT.store(false,Ordering::Relaxed)}
 let backend=Backend{host:(),files:Arc::new(Mutex::new(Store::default())),hooks:Hooks{wall}};
 let missing=case=="missing"||case=="missing-after";let path=if missing{b"/missing".as_slice()}else{b"/res/themes/Default.ini".as_slice()};
 let options=OpenOptions{access:Access::Read,create:false,exclusive:false,truncate:false,directory:false,follow_links:true,permissions:Permissions{read:true,write:false,execute:false}.into()};
 let result=backend.open(path,options);let store=backend.files.lock().unwrap();
 if case=="denied"{assert!(matches!(result,Err(Error::Denied)));assert_eq!((store.resolves,store.opens),(0,0));}
 else if now>450_000_000_000 && !cfg!(feature="test-browser-local-desktop") {assert!(matches!(result,Err(Error::TimedOut)));assert_eq!(errno(result.err().unwrap()),110);assert_eq!((store.resolves,store.opens),(0,0));}
 else {assert_eq!((store.resolves,store.opens),(1,1));if missing{assert!(matches!(result,Err(Error::Missing)));assert_eq!(errno(result.err().unwrap()),2)}else{assert!(result.is_ok())}}
 println!("case={case} now_ns={now} filesystem_resolves={} filesystem_opens={} local={}",store.resolves,store.opens,cfg!(feature="test-browser-local-desktop"));
}
