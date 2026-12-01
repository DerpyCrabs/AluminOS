//! Inert context/console/sample state; no hardware Host/Frames or hypercall.
use std::{cell::Cell,fmt::Write,sync::atomic::{AtomicBool,AtomicU64,AtomicUsize,Ordering}};
mod arch {pub mod wall_clock {use core::sync::atomic::{AtomicBool,Ordering}; /* CADENCE */}}
#[derive(Clone,Copy)]struct Sample {unix_ns:u64,paired_ns:u64,received_ns:u64}
#[derive(Debug)]pub enum Error {Denied,TimedOut,Overflow}
mod native {pub type Result<T>=ResultAlias<T>;type ResultAlias<T>=core::result::Result<T,super::Error>;pub use super::Error;}
#[derive(Debug)]struct Timestamp {seconds:i64,nanos:u32}
mod board {
    pub mod network {
        pub enum FreshClock { Paired, Firmware {} }
    }
}
use board::network::FreshClock as Clock;
static RTC: std::sync::OnceLock<(u64,u64)> = std::sync::OnceLock::new();
mod native_http {
    pub fn fallback_time(_: u64, _: Option<(u64,u64)>) -> Option<(u64,u32)> {
        panic!("paired clock fixture unexpectedly used fallback")
    }
}
struct Host;
impl Host { fn now_ns(&self) -> u64 { NOW.load(Ordering::Relaxed) } }
impl Clock { /* OBSERVATION */ fn read(&self, _: u64) -> Option<(u64, u32)> { panic!("expected paired clock") } }
static NOW:AtomicU64=AtomicU64::new(0);
static SOURCE_ACTIVE:AtomicBool=AtomicBool::new(false);
impl Clock {fn fresh_sample(&self)->Option<(Sample,u64)>{SOURCE_ACTIVE.store(true,Ordering::Relaxed);let delta=NOW.load(Ordering::Relaxed);let sample=Sample{unix_ns:1_000_000_000_000+delta,paired_ns:7_000_000_000+delta,received_ns:7_000_000_001+delta};SOURCE_ACTIVE.store(false,Ordering::Relaxed);Some((sample,7_000_000_000))}}
struct Services {host:Host,clock:Clock,console_busy:AtomicBool}
static SERVICES:Services=Services{host:Host,clock:Clock::Paired,console_busy:AtomicBool::new(false)};
fn context_ok()->bool{true}fn services()->Option<&'static Services>{Some(&SERVICES)}
static CLOCK_CADENCE:arch::wall_clock::Cadence=arch::wall_clock::Cadence::new();
static FAIL_WRITE:AtomicBool=AtomicBool::new(false);
static RECORDS:AtomicUsize=AtomicUsize::new(0);
static BOUNDARY:AtomicUsize=AtomicUsize::new(0);
struct Console {line:[u8;256],used:usize}
impl Write for Console{fn write_str(&mut self,s:&str)->std::fmt::Result{if FAIL_WRITE.load(Ordering::Relaxed){return Err(std::fmt::Error)}let end=self.used+s.len();if end>self.line.len(){return Err(std::fmt::Error)}self.line[self.used..end].copy_from_slice(s.as_bytes());self.used=end;Ok(())}}
fn foreground_console(mut f:impl FnMut(&mut Console)){
 assert!(!SOURCE_ACTIVE.load(Ordering::Relaxed));assert!(!SERVICES.console_busy.swap(true,Ordering::Relaxed));
 let mut c=Console{line:[0;256],used:0};f(&mut c);
 let text=std::str::from_utf8(&c.line[..c.used]).unwrap();
 if text.contains("reason=2"){BOUNDARY.fetch_add(1,Ordering::Relaxed);assert!(text.contains("paired-ns=457000000000"));}
 RECORDS.fetch_add(1,Ordering::Relaxed);SERVICES.console_busy.store(false,Ordering::Relaxed);
}
fn boundary_fatal(name:&str)->!{panic!("{name}")}
/* WALL */
struct Count;
std::thread_local!{static ALLOC:Cell<(bool,usize)>=const{Cell::new((false,0))};}
unsafe impl std::alloc::GlobalAlloc for Count {unsafe fn alloc(&self,l:std::alloc::Layout)->*mut u8{ALLOC.with(|c|{let(on,n)=c.get();if on{c.set((on,n+1))}});unsafe{std::alloc::System.alloc(l)}}unsafe fn dealloc(&self,p:*mut u8,l:std::alloc::Layout){unsafe{std::alloc::System.dealloc(p,l)}}}
#[global_allocator]static COUNT:Count=Count;
fn main(){let mode=std::env::args().nth(1).unwrap();if mode=="busy"{SERVICES.console_busy.store(true,Ordering::Relaxed)}if mode=="writefail"{FAIL_WRITE.store(true,Ordering::Relaxed)}
 for delta in [0,420_000_000_000,449_999_999_999,450_000_000_000,477_000_000_000,480_000_000_000]{NOW.store(delta,Ordering::Relaxed);ALLOC.with(|c|c.set((true,0)));let value=wall().unwrap();let count=ALLOC.with(|c|{let n=c.get().1;c.set((false,n));n});assert_eq!(count,0);assert_eq!(value.seconds,1000+(delta/1_000_000_000)as i64);assert_eq!(value.nanos,(delta%1_000_000_000)as u32);}
 assert_eq!(RECORDS.load(Ordering::Relaxed),4);assert_eq!(BOUNDARY.load(Ordering::Relaxed),1);println!("actual wall/cadence: zero alloc, first450s record, actual fresh returns, no guard overlap");}
