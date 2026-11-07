//! Bounded, allocation-free observations. External readers validate both sequence
//! words. A short local mask prevents preemption of the writer; cross-CPU
//! contention still drops an event instead of spinning in an IRQ.
#![forbid(unsafe_code)]
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
// Retain startup scheduling bursts between 250 ms external snapshots.
pub const CAPACITY: usize = 16384;
pub const MAGIC: u64 = 0x3152435458554c41; // ALUXTCR1, little endian
#[repr(C)]
pub struct Record {
    pub begin: AtomicU64,
    pub ns: AtomicU64,
    pub kind: AtomicU64,
    pub view: AtomicU64,
    pub operation: AtomicU64,
    pub detail: AtomicU64,
    pub end: AtomicU64,
}
impl Record {
    const fn new() -> Self { Self { begin:AtomicU64::new(0),ns:AtomicU64::new(0),kind:AtomicU64::new(0),view:AtomicU64::new(0),operation:AtomicU64::new(0),detail:AtomicU64::new(0),end:AtomicU64::new(0) } }
}
#[repr(C)]
pub struct Buffer {
    pub magic: u64,
    pub version: u64,
    pub capacity: u64,
    pub record_bytes: u64,
    pub sequence: AtomicU64,
    pub dropped: AtomicU64,
    pub records: [Record;CAPACITY],
}
impl Buffer {
    pub const fn new() -> Self { Self { magic:MAGIC,version:1,capacity:CAPACITY as u64,record_bytes:56,
        sequence:AtomicU64::new(0),dropped:AtomicU64::new(0),records:[const {Record::new()};CAPACITY] } }
    fn append(&self,ns:u64,kind:u64,view:u64,operation:u64,detail:u64) {
        let sequence=self.sequence.load(Ordering::Relaxed)+1;
        let slot=&self.records[(sequence as usize-1)%CAPACITY];
        // Invalidate both ends before changing payload. External reads can race
        // a wrap; an old begin cannot validate a newly written payload/end.
        slot.begin.store(0,Ordering::SeqCst);slot.end.store(0,Ordering::SeqCst);
        slot.ns.store(ns,Ordering::SeqCst);slot.kind.store(kind,Ordering::SeqCst);
        slot.view.store(view,Ordering::SeqCst);slot.operation.store(operation,Ordering::SeqCst);
        slot.detail.store(detail,Ordering::SeqCst);slot.end.store(sequence,Ordering::SeqCst);
        slot.begin.store(sequence,Ordering::SeqCst);self.sequence.store(sequence,Ordering::Release);
    }
}
pub static BUFFER:Buffer=Buffer::new();
static MODEL_REVISION:AtomicU64=AtomicU64::new(0);
static FRAME_REVISION:AtomicU64=AtomicU64::new(0);
pub fn revision()->u64 {MODEL_REVISION.load(Ordering::Acquire)}
pub fn enter_frame(revision:u64)->u64 {FRAME_REVISION.swap(revision,Ordering::Relaxed)}
pub fn frame_revision()->u64 {FRAME_REVISION.load(Ordering::Relaxed)}
static WRITER:AtomicBool=AtomicBool::new(false);
/// Only the renderer's execution intervals are needed for paint CPU time.
/// Tracing every SMP service switch floods the frame ring during startup.
pub struct TaskObservation(AtomicU64);
impl TaskObservation {
    pub const fn new()->Self { Self(AtomicU64::new(0)) }
    pub fn select(&self, task:u64)->Result<(),()> {
        if task==0 {return Err(())}
        self.0.compare_exchange(0,task,Ordering::Release,Ordering::Relaxed).map(|_|()).map_err(|_|())
    }
    pub fn contains(&self, task:u64)->bool {task!=0 && self.0.load(Ordering::Acquire)==task}
}
pub static PAINT_TASK:TaskObservation=TaskObservation::new();
static SCANOUT_STARTED:AtomicBool=AtomicBool::new(false);
pub fn scanout_started()->bool {SCANOUT_STARTED.load(Ordering::Relaxed)}
pub fn record(ns:u64,kind:u64,view:u64,operation:u64,detail:u64) {
    // No allocation, clock read, scheduling or callbacks in this section.
    // Otherwise a local IRQ/task switch can run another writer while the
    // interrupted writer owns WRITER, losing observations on a single CPU.
    #[cfg(not(test))]
    crate::arch::runtime::with_local_interrupts_masked(||record_inner(ns,kind,view,operation,detail));
    #[cfg(test)]
    record_inner(ns,kind,view,operation,detail);
}
fn record_inner(ns:u64,kind:u64,view:u64,operation:u64,detail:u64) {
    if WRITER.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_err() {
        BUFFER.dropped.fetch_add(1,Ordering::Relaxed);return;
    }
    BUFFER.append(ns,kind,view,operation,detail);
    if kind==29 || kind==46 {SCANOUT_STARTED.store(true,Ordering::Relaxed);}
    if kind==10 || kind==22 {MODEL_REVISION.store(BUFFER.sequence.load(Ordering::Relaxed),Ordering::Release); }
    WRITER.store(false,Ordering::Release);
}
pub fn location(image_physical:u64,image_virtual:u64)->(u64,usize) {
    let address=&BUFFER as *const Buffer as u64;
    (image_physical.checked_add(address.checked_sub(image_virtual).expect("trace in kernel image")).expect("trace physical address"),core::mem::size_of::<Buffer>())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "release-mode observer overhead measurement on a runner"]
    fn observation_cost() {
        static TEST_BUFFER:Buffer=Buffer::new();
        let buffer=&TEST_BUFFER;
        let start=std::time::Instant::now();
        for n in 0..100_000 {buffer.append(core::hint::black_box(n),3,4,n,5);}
        let elapsed=start.elapsed();
        assert_eq!(buffer.sequence.load(Ordering::Relaxed),100_000);
        println!("trace append: {:.1} ns/event (100000 records, no clock read)",elapsed.as_nanos() as f64/100_000.0);
    }
    #[test]
    fn paint_observation_excludes_service_switches_and_cannot_be_reassigned() {
        let observation=TaskObservation::new();
        assert!(!observation.contains(0));assert!(!observation.contains(7));
        assert_eq!(observation.select(0),Err(()));
        assert_eq!(observation.select(14),Ok(()));
        for task in [0,7,8,18] {assert!(!observation.contains(task));}
        assert!(observation.contains(14));assert_eq!(observation.select(7),Err(()));
        assert!(observation.contains(14));
    }
    #[test]
    fn stable_layout_and_wrap_have_no_stale_committed_records() {
        assert_eq!(core::mem::size_of::<Record>(),56);
        assert_eq!(core::mem::offset_of!(Buffer,records),48);
        static TEST_BUFFER:Buffer=Buffer::new();
        let buffer=&TEST_BUFFER;
        for n in 1..=(CAPACITY as u64+2) {buffer.append(n*10,3,4,n,5);}
        assert_eq!(buffer.sequence.load(Ordering::Relaxed),CAPACITY as u64+2);
        for index in 0..2 {
            let r=&buffer.records[index];let n=CAPACITY as u64+index as u64+1;
            assert_eq!(r.begin.load(Ordering::Relaxed),n);assert_eq!(r.end.load(Ordering::Relaxed),n);
            assert_eq!(r.ns.load(Ordering::Relaxed),n*10);assert_eq!(r.operation.load(Ordering::Relaxed),n);
        }
    }
}
