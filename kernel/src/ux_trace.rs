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
    // Separate retention so scheduler and frame traffic cannot evict input samples.
    input_sequence: AtomicU64,
    input_records: [Record; 512],
}
impl Buffer {
    pub const fn new() -> Self { Self { magic:MAGIC,version:1,capacity:CAPACITY as u64,record_bytes:56,
        sequence:AtomicU64::new(0),dropped:AtomicU64::new(0),records:[const {Record::new()};CAPACITY],
        input_sequence: AtomicU64::new(0), input_records: [const {Record::new()}; 512] } }
    /// Visit recent committed presents newest first. Read both sequence words
    /// so a concurrent writer wrapping this slot cannot mix two frames.
    pub fn recent_presents(&self, limit: usize, mut visit: impl FnMut(u64,u64,u64,u64)) {
        self.recent(46, limit, |seq,_,output,frame,stamp|visit(seq,output,frame,stamp));
    }
    pub fn recent_input_latency(&self, visit: impl FnMut(u64)) {
        let mut visit=visit;
        self.recent_input(42, 256, |_,end,_,start,redraw| {
            if redraw==1 && let Some(elapsed)=end.checked_sub(start) {visit(elapsed);}
        });
    }
    /// Matched routing and completion stamps from the same input transaction.
    /// A trace wrap or a dropped route simply leaves that sample unattributed.
    pub fn recent_input_stages(&self, mut visit:impl FnMut(u64,u64)) {
        extern crate alloc;
        let mut ends=alloc::collections::BTreeMap::new();
        self.recent_input(42,256,|_,end,_,start,redraw| {
            if redraw==1 {ends.insert(start,end);}
        });
        self.recent_input(40,256,|_,route,_,start,redraw| {
            if redraw==1 && let Some(end)=ends.remove(&start)
                && let (Some(before),Some(after))=(route.checked_sub(start),end.checked_sub(route)) {
                visit(before,after);
            }
        });
    }
    /// Match redraw receipts to the display and frame they actually used.
    /// Each affected output contributes its own sample when both records survive.
    pub fn recent_input_scanout(&self, mut visit: impl FnMut(u64, u64)) {
        extern crate alloc;
        let mut redraws = alloc::collections::BTreeSet::new();
        self.recent_input(42, 256, |_, end, _, start, redraw| {
            if redraw == 1 { redraws.insert((start, end)); }
        });
        let mut frames = alloc::collections::BTreeMap::new();
        self.recent(46, 512, |_, observed, output, frame, stamp| {
            if stamp != 0 && stamp <= observed {
                frames.insert((output, frame), (stamp, observed));
            }
        });
        self.recent(56, 512, |_, end, output, start, frame| {
            if redraws.contains(&(start, end))
                && let Some(&(stamp, observed)) = frames.get(&(output, frame))
                && start <= stamp && observed <= end {
                visit(stamp - start, observed - stamp);
            }
        });
    }
    /// Return committed media, layout and presentation records after the cursor.
    /// A page never exports memory-address diagnostics from the shared ring.
    pub fn video_events(&self, cursor:u64, mut visit:impl FnMut([u64;6])) -> (u64,u64) {
        let last = self.sequence.load(Ordering::Acquire);
        let oldest = last.saturating_sub(CAPACITY as u64);
        let mut next = cursor.max(oldest);
        let mut count = 0;
        while next < last && count < 300 {
            let seq = next + 1;
            let record = &self.records[((seq - 1) % CAPACITY as u64) as usize];
            if record.begin.load(Ordering::SeqCst) != seq { break; }
            let kind = record.kind.load(Ordering::SeqCst);
            let row = [seq, record.ns.load(Ordering::SeqCst), kind, record.view.load(Ordering::SeqCst),
                record.operation.load(Ordering::SeqCst), record.detail.load(Ordering::SeqCst)];
            if record.end.load(Ordering::SeqCst) != seq { break; }
            if matches!(kind, 18..=24 | 44..=46 | 58..=66) {
                visit(row);
                count += 1;
            }
            next = seq;
        }
        (oldest,next)
    }
    fn recent(&self, kind:u64, limit:usize, visit:impl FnMut(u64,u64,u64,u64,u64)) {
        Self::read_records(&self.records, &self.sequence, kind, limit, visit);
    }
    fn recent_input(&self, kind:u64, limit:usize, visit:impl FnMut(u64,u64,u64,u64,u64)) {
        Self::read_records(&self.input_records, &self.input_sequence, kind, limit, visit);
    }
    fn read_records(records:&[Record], counter:&AtomicU64, kind:u64, limit:usize, mut visit:impl FnMut(u64,u64,u64,u64,u64)) {
        let last=counter.load(Ordering::Acquire);
        let mut emitted=0;
        for sequence in (last.saturating_sub(records.len() as u64)..last).rev().map(|n|n+1) {
            if emitted==limit {break;}
            let r=&records[(sequence as usize-1)%records.len()];
            if r.begin.load(Ordering::SeqCst)!=sequence || r.kind.load(Ordering::SeqCst)!=kind {continue;}
            let ns=r.ns.load(Ordering::SeqCst);
            let output=r.view.load(Ordering::SeqCst);
            let frame=r.operation.load(Ordering::SeqCst);
            let stamp=r.detail.load(Ordering::SeqCst);
            if r.end.load(Ordering::SeqCst)==sequence {visit(sequence,ns,output,frame,stamp);emitted+=1;}
        }
    }
    fn append(&self,ns:u64,kind:u64,view:u64,operation:u64,detail:u64) {
        Self::write_record(&self.records, &self.sequence, ns, kind, view, operation, detail);
        if detail == 1 && matches!(kind, 40 | 42) {
            Self::write_record(&self.input_records, &self.input_sequence, ns, kind, view, operation, detail);
        }
    }
    fn write_record(records:&[Record], counter:&AtomicU64, ns:u64, kind:u64, view:u64, operation:u64, detail:u64) {
        let sequence=counter.load(Ordering::Relaxed)+1;
        let slot=&records[(sequence as usize-1)%records.len()];
        // Invalidate both ends before changing payload. External reads can race
        // a wrap; an old begin cannot validate a newly written payload/end.
        slot.begin.store(0,Ordering::SeqCst);slot.end.store(0,Ordering::SeqCst);
        slot.ns.store(ns,Ordering::SeqCst);slot.kind.store(kind,Ordering::SeqCst);
        slot.view.store(view,Ordering::SeqCst);slot.operation.store(operation,Ordering::SeqCst);
        slot.detail.store(detail,Ordering::SeqCst);slot.end.store(sequence,Ordering::SeqCst);
        slot.begin.store(sequence,Ordering::SeqCst);counter.store(sequence,Ordering::Release);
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
    (image_physical.checked_add(address.checked_sub(image_virtual).expect("trace in kernel image")).expect("trace physical address"),core::mem::offset_of!(Buffer, input_sequence))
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
        let observation=&PAINT_TASK;
        assert!(!observation.contains(0));assert!(!observation.contains(7));
        assert_eq!(observation.select(0),Err(()));
        assert_eq!(observation.select(14),Ok(()));
        for task in [0,7,8,18] {assert!(!observation.contains(task));}
        assert!(observation.contains(14));assert_eq!(observation.select(7),Err(()));
        assert!(observation.contains(14));
    }
    #[test]
    fn video_pages_exclude_address_events_and_resume_from_last_examined_slot() {
        static TRACE:Buffer=Buffer::new();
        TRACE.append(1,35,0,9,0xdeadbeef);
        for i in 0..301 { TRACE.append(i,63,i,2,3); }
        let mut count = 0;
        assert_eq!(TRACE.video_events(0, |row| { assert_eq!(row[2],63); count+=1; }), (0,301));
        assert_eq!(count,300);
        assert_eq!(TRACE.video_events(301, |row| assert_eq!(row[0],302)), (0,302));
    }
    #[test]
    fn presents_skip_uncommitted_and_unrelated_events() {
        static TRACE:Buffer=Buffer::new();
        TRACE.append(10,46,0,8,9);
        TRACE.append(11,45,1,7,10);
        TRACE.append(12,46,1,7,11);
        TRACE.append(13,46,1,8,12);
        TRACE.records[3].end.store(0,Ordering::SeqCst);
        let mut rows=std::vec::Vec::new();
        TRACE.recent_presents(1,|s,o,f,t|rows.push((s,o,f,t)));
        assert_eq!(rows,[(3,1,7,11)]);
    }
    #[test]
    fn scanout_latency_uses_only_outputs_acknowledged_for_the_redraw() {
        static TRACE: Buffer = Buffer::new();
        TRACE.append(18,46,1,2,16);
        TRACE.append(20,46,0,2,12);
        TRACE.append(21,46,2,2,0);
        TRACE.append(24,56,0,10,2);
        TRACE.append(24,56,2,10,2);
        TRACE.append(24,42,0,10,1);
        TRACE.append(26,56,1,11,2);
        TRACE.append(26,42,0,11,0);
        let mut samples = std::vec::Vec::new();
        TRACE.recent_input_scanout(|latency, age| samples.push((latency, age)));
        assert_eq!(samples,[(2,8)]);
    }
    #[test]
    fn input_latency_counts_only_completed_redraws() {
        static TRACE:Buffer=Buffer::new();
        TRACE.append(16,40,0,12,1);
        TRACE.append(20,42,0,12,1);
        TRACE.append(21,42,0,14,0);
        TRACE.append(22,41,0,15,1);
        TRACE.append(23,42,0,24,1);
        for n in 0..CAPACITY { TRACE.append(30+n as u64,46,0,0,0); }
        let mut samples=std::vec::Vec::new();
        TRACE.recent_input_latency(|ns|samples.push(ns));
        assert_eq!(samples,[8]);
        let mut stages=std::vec::Vec::new();
        TRACE.recent_input_stages(|a,b|stages.push((a,b)));
        assert_eq!(stages,[(4,4)]);
    }
    #[test]
    fn published_frame_retains_model_revision_and_scanout_state() {
        record(8, 10, 0, 0, 0);
        let model = revision();
        assert_ne!(model, 0);
        let previous = enter_frame(model);
        assert_eq!(frame_revision(), model);
        assert_eq!(enter_frame(previous), model);
        record(9, 46, 0, 0, 0);
        assert!(scanout_started());
        let virtual_base = core::ptr::from_ref(&BUFFER) as u64 - 4096;
        assert_eq!(location(8192, virtual_base), (12288, 48 + CAPACITY * 56));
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
