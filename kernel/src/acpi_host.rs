//! Sole-bootstrap-thread uACPI Host. No C code runs in assembly interrupt entry.
//! Construction is an unsafe platform capability transfer; see ADR0023.
use aluminos_acpi::host::{HostError, Result};
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Reject driver-supplied oversized windows before entering the finite page
/// publication journal. Resource reservations are independent of CPU mappings.
pub(crate) fn bar_window_span(resource:Span,offset:u64,bytes:u64,max_pages:u64)->Result<Span> {
    let requested=Span::new(resource.start.checked_add(offset).ok_or(HostError::Invalid)?,bytes)?;
    if !resource.contains(requested) {return Err(HostError::Invalid);}
    if max_pages==0 || requested.pages()?.bytes()/4096>max_pages {return Err(HostError::Unsupported);}
    Ok(requested)
}

/// Extend only the last retained mapping's physical prefix, preserving its VA
/// and memory attributes. Other overlaps must remain rejected by the caller.
pub(crate) fn mapping_extension(old:Span,new:Span,virtual_start:u64,next_va:u64)->Result<(Span,Span)> {
    if old.start!=new.start || new.end<=old.end || old.start%4096!=0 || old.end%4096!=0
        || new.end%4096!=0 || virtual_start%4096!=0
        || virtual_start.checked_add(old.bytes())!=Some(next_va) {return Err(HostError::Denied);}
    let physical=Span::new(old.end,new.end-old.end)?;
    Ok((physical,Span::new(next_va,physical.bytes())?))
}

/// Reserve metadata before publishing a retained mapping. The authorized VA
/// aperture bounds mapping count; metadata must not impose a smaller device limit.
pub(crate) fn reserve_mapping_slot<T>(maps:&mut alloc::vec::Vec<Option<T>>,va:Span,aperture_end:u64)->Result<usize> {
    if va.end>aperture_end {return Err(HostError::NoMemory);}
    if let Some(slot)=maps.iter().position(Option::is_none) {return Ok(slot);}
    maps.try_reserve(1).map_err(|_|HostError::NoMemory)?;
    let slot=maps.len();
    maps.push(None);
    Ok(slot)
}

/// Translate a BAR-relative scalar access through a currently owned CPU window.
/// The complete resource stays reserved even when only this subrange is mapped.
pub(crate) fn bar_window_offset(resource: Span, mapped: Span, offset: u64, bytes: usize) -> Result<usize> {
    if bytes == 0 || !resource.contains(mapped) { return Err(HostError::Invalid); }
    let access=Span::new(resource.start.checked_add(offset).ok_or(HostError::Invalid)?,bytes as u64)?;
    if !resource.contains(access) { return Err(HostError::Invalid); }
    if !mapped.contains(access) { return Err(HostError::Denied); }
    usize::try_from(access.start-mapped.start).map_err(|_|HostError::Invalid)
}

/// Mutable-state exclusion plus sticky health publication for independent,
/// immutable counter reads and owned mappings. Device State remains CPU0-only;
/// shared-service callers must authenticate their index through the architecture.
pub(crate) struct HostAdmission {
    busy: AtomicBool,
    poisoned: AtomicBool,
    foreground: AtomicBool,
}
pub(crate) struct HostAdmissionGuard<'a>(&'a HostAdmission);
impl HostAdmission {
    pub(crate) const fn new() -> Self {
        Self { busy: AtomicBool::new(false), poisoned: AtomicBool::new(false), foreground: AtomicBool::new(true) }
    }
    pub(crate) fn enter(&self) -> Option<HostAdmissionGuard<'_>> {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok().map(|_| HostAdmissionGuard(self))
    }
    // An independent CounterReader owns its scale and never borrows State.
    // A read from a callback inside a CPU0 device transaction is safe too.
    pub(crate) fn independent_clock_allowed(&self) -> bool {
        !self.poisoned.load(Ordering::Acquire)
    }
    pub(crate) fn counter_read_allowed(&self) -> bool {
        !self.busy.load(Ordering::Acquire) && self.independent_clock_allowed()
    }
    pub(crate) fn shared_read_allowed(&self, cpu: usize) -> bool {
        !self.poisoned.load(Ordering::Acquire)
            && (cpu != 0 || !self.busy.load(Ordering::Acquire))
    }
    pub(crate) fn shared_mapping_allowed(&self, cpu: usize) -> bool {
        self.shared_read_allowed(cpu)
            && (cpu != 0 || self.foreground.load(Ordering::Acquire))
    }
    pub(crate) fn poison(&self) { self.poisoned.store(true, Ordering::Release); }
    pub(crate) fn foreground_available(&self) -> bool {
        self.counter_read_allowed() && self.foreground.load(Ordering::Acquire)
    }
}
impl HostAdmissionGuard<'_> {
    pub(crate) fn poison(&self) { self.0.poison(); }
    pub(crate) fn publish_foreground(&self, allowed: bool) {
        self.0.foreground.store(allowed, Ordering::Release);
    }
}
impl Drop for HostAdmissionGuard<'_> {
    fn drop(&mut self) { self.0.busy.store(false, Ordering::Release); }
}

/// Mutable bootstrap device state has one CPU owner. Shared services use their
/// independent capabilities and must never enter this state transaction.
pub(crate) fn bootstrap_state_allowed(cpu: Option<usize>) -> bool { cpu == Some(0) }

pub(crate) fn foreground_state_allowed(poisoned: bool, irq_depth: usize, work_depth: usize) -> bool {
    !poisoned && irq_depth == 0 && work_depth == 0
}

/// Activity-grace bookkeeping; publication grants no device or sleep authority.
/// NoHint/Exhausted only remove this additional veto; neither grants sleep.
/// Existing source, scheduler, timer-lease and architecture checks remain required.

#[allow(dead_code)]
pub(crate) mod primary_idle_activity {
    use core::sync::atomic::{AtomicBool,AtomicU64,AtomicUsize,Ordering};
    pub(crate) const MAX_WINDOW_NS:u64=16_000_000;
    pub(crate) const MAX_CHECKS:u32=4096;
    fn identity()->Option<usize> {
        static NEXT:AtomicUsize=AtomicUsize::new(1);
        NEXT.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)).ok()
    }
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    pub(crate) struct InputReceipt {source:usize,generation:u64,received:u64}
    /// Pure producer model only; not an atomic publication implementation.
    pub(crate) struct Source {owner:usize,generation:u64,last_now:Option<u64>,disabled:bool}
    impl Source {
        pub(crate) fn new()->Option<Self> {Some(Self {owner:identity()?,generation:0,last_now:None,disabled:false})}
        pub(crate) fn input(&mut self,now:u64)->Option<InputReceipt> {
            if self.disabled {return None;}
            if self.last_now.is_some_and(|previous|now<previous) {self.disabled=true;return None;}
            let Some(generation)=self.generation.checked_add(1) else {self.disabled=true;return None;};
            self.generation=generation;self.last_now=Some(now);
            Some(InputReceipt {source:self.owner,generation,received:now})
        }
    }
    /// One immutable, source-bound publication channel. No allocation, retry,
    /// scheduler operation or mutable Host/Runtime access occurs on publication.
    /// All shared fields use SeqCst so the scalar read order is explicit on ARM.
    pub(crate) struct Publication {
        owner:usize,sequence:AtomicU64,received:AtomicU64,disabled:AtomicBool,
    }
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    enum Snapshot {Empty(usize),Input(InputReceipt),Unstable,Disabled(usize)}
    #[derive(Clone,Copy,Debug)]
    pub(crate) struct Admission {snapshot:Snapshot,decision:Decision}
    impl Admission {
        pub(crate) fn withholds_idle(self)->bool {self.decision.withholds_idle()}
    }
    pub(crate) fn foreground_admitted(poisoned:bool,irq_depth:usize,work_depth:usize,lease_active:bool)->bool {
        super::foreground_state_allowed(poisoned,irq_depth,work_depth) && !lease_active
    }
    struct Writing<'a> {publication:&'a Publication,odd:u64,received:u64,active:bool}
    impl Writing<'_> {
        fn commit(mut self)->bool {
            let p=self.publication;
            if p.disabled.load(Ordering::SeqCst) || p.sequence.load(Ordering::SeqCst)!=self.odd {
                p.disable();self.active=false;return false;
            }
            p.received.store(self.received,Ordering::SeqCst);
            p.sequence.store(self.odd+1,Ordering::SeqCst); // checked before begin
            self.active=false;!p.disabled.load(Ordering::SeqCst)
        }
    }
    impl Drop for Writing<'_> {
        fn drop(&mut self) {if self.active {self.publication.disable();}}
    }
    impl Publication {
        pub(crate) fn new()->Option<Self> {
            Some(Self {owner:identity()?,sequence:AtomicU64::new(0),received:AtomicU64::new(0),disabled:AtomicBool::new(false)})
        }
        pub(crate) fn grace(&self,window_ns:u64,checks:u32)->Option<Grace> {Grace::for_source(self.owner,window_ns,checks)}
        pub(crate) fn disable(&self) {self.disabled.store(true,Ordering::SeqCst);}
        fn begin(&self,now:u64)->Option<Writing<'_>> {
            if self.disabled.load(Ordering::SeqCst) {return None;}
            let previous=self.sequence.load(Ordering::SeqCst);
            if previous&1!=0 || previous.checked_add(2).is_none() {self.disable();return None;}
            if self.sequence.compare_exchange(previous,previous+1,Ordering::SeqCst,Ordering::SeqCst).is_err() {
                self.disable();return None;
            }
            let write=Writing {publication:self,odd:previous+1,received:now,active:true};
            if previous!=0 && now<self.received.load(Ordering::SeqCst) {drop(write);return None;}
            Some(write)
        }
        pub(crate) fn publish(&self,now:u64)->bool {
            self.begin(now).is_some_and(Writing::commit)
        }
        fn finish_snapshot(&self,first:u64,received:u64,last:u64)->Snapshot {
            if self.disabled.load(Ordering::SeqCst) {return Snapshot::Disabled(self.owner);}
            if first!=last || last&1!=0 {return Snapshot::Unstable;}
            if last==0 {Snapshot::Empty(self.owner)} else {
                Snapshot::Input(InputReceipt {source:self.owner,generation:last/2,received})
            }
        }
        fn snapshot(&self)->Snapshot {
            let first=self.sequence.load(Ordering::SeqCst);
            let received=self.received.load(Ordering::SeqCst);
            let last=self.sequence.load(Ordering::SeqCst);
            self.finish_snapshot(first,received,last)
        }
        /// Only the foreground dispatcher owns the mutable grace. A foreign
        /// receipt or an in-flight/racing publication can only veto this attempt.
        pub(crate) fn admit(&self,grace:&mut Grace,now:u64)->Admission {
            let snapshot=self.snapshot();
            if grace.source!=self.owner || snapshot==Snapshot::Unstable {
                return Admission {snapshot,decision:Decision::Changed};
            }
            match snapshot {
                Snapshot::Input(input)=>{grace.observe(input,now);},
                Snapshot::Disabled(_)=>grace.disabled=true,
                _=>{},
            }
            let decision=grace.decision(grace.receipt(),now);
            Admission {snapshot,decision}
        }
        /// This is an additional freshness predicate, never sleep permission.
        pub(crate) fn unchanged(&self,admission:Admission)->bool {
            !admission.withholds_idle() && admission.snapshot!=Snapshot::Unstable && self.snapshot()==admission.snapshot
        }
    }
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    pub(crate) struct Receipt {owner:usize,generation:u64,disabled:bool}
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    pub(crate) enum Decision {NoHint,Veto,Changed,Exhausted}
    impl Decision {
        pub(crate) fn withholds_idle(self)->bool {matches!(self,Self::Veto|Self::Changed)}
    }
    struct Window {expires:u64,remaining:u32}
    pub(crate) struct Grace {
        owner:usize,source:usize,generation:u64,disabled:bool,last_now:Option<u64>,last_input:Option<u64>,
        window_ns:u64,checks:u32,window:Option<Window>,
    }
    impl Grace {
        pub(crate) fn new(source:&Source,window_ns:u64,checks:u32)->Option<Self> {
            Self::for_source(source.owner,window_ns,checks)
        }
        fn for_source(source:usize,window_ns:u64,checks:u32)->Option<Self> {
            if window_ns==0 || window_ns>MAX_WINDOW_NS || checks==0 || checks>MAX_CHECKS {return None;}
            Some(Self {owner:identity()?,source,generation:0,disabled:false,last_now:None,last_input:None,
                window_ns,checks,window:None})
        }
        pub(crate) fn receipt(&self)->Receipt {Receipt {owner:self.owner,generation:self.generation,disabled:self.disabled}}
        fn clock(&mut self,now:u64)->bool {
            if self.disabled {return false;}
            if self.last_now.is_some_and(|previous|now<previous) {self.disabled=true;return false;}
            self.last_now=Some(now);true
        }
        /// Consume a new source-bound input, at most once. Expiry is based on
        /// physical receipt time, never consumer time. Late batches belonging
        /// to the previous window cannot extend it, even after it has expired.
        pub(crate) fn observe(&mut self,input:InputReceipt,now:u64)->bool {
            if input.source!=self.source || input.generation<=self.generation {return false;}
            if !self.clock(now) {return false;}
            if input.received>now || self.last_input.is_some_and(|previous|input.received<previous) {
                self.disabled=true;return false;
            }
            let Some(expires)=input.received.checked_add(self.window_ns) else {self.disabled=true;return false;};
            if self.window.as_ref().is_none_or(|window|input.received>=window.expires) {
                self.window=Some(Window {expires,remaining:self.checks});
            }
            self.generation=input.generation;self.last_input=Some(input.received);true
        }
        /// A changed/foreign receipt requires a fresh outer-loop observation.
        /// It never consumes budget or refreshes activity. Only a fresh receipt
        /// may consume one bounded veto; observing time alone never starts one.
        pub(crate) fn decision(&mut self,receipt:Receipt,now:u64)->Decision {
            if receipt!=self.receipt() {return Decision::Changed;}
            if !self.clock(now) {return Decision::Exhausted;}
            let Some(window)=self.window.as_mut() else {return Decision::NoHint;};
            if now>=window.expires {return Decision::NoHint;}
            if window.remaining==0 {return Decision::Exhausted;}
            window.remaining-=1;Decision::Veto
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn setup(window:u64,checks:u32)->(Source,Grace) {
            let source=Source::new().unwrap();let grace=Grace::new(&source,window,checks).unwrap();(source,grace)
        }
        fn input(source:&mut Source,state:&mut Grace,now:u64)->InputReceipt {
            let receipt=source.input(now).unwrap();assert!(state.observe(receipt,now));receipt
        }
        #[test]
        fn primary_idle_activity_requires_input_and_expires_at_equality() {
            let (mut source,mut state)=setup(16,3);
            for now in [0,1,100] {assert_eq!(state.decision(state.receipt(),now),Decision::NoHint);}
            input(&mut source,&mut state,100);let receipt=state.receipt();
            assert_eq!(state.decision(receipt,115),Decision::Veto);
            assert_eq!(state.decision(receipt,116),Decision::NoHint);
            assert_eq!(state.decision(receipt,117),Decision::NoHint);
        }
        #[test]
        fn primary_idle_activity_burst_cannot_extend_or_refill_exhausted_window() {
            let (mut source,mut state)=setup(16,2);input(&mut source,&mut state,100);
            assert_eq!(state.decision(state.receipt(),100),Decision::Veto);
            let old=state.receipt();input(&mut source,&mut state,110);
            assert_eq!(state.decision(old,110),Decision::Changed);
            assert_eq!(state.decision(state.receipt(),110),Decision::Veto);
            input(&mut source,&mut state,115);
            assert_eq!(state.decision(state.receipt(),115),Decision::Exhausted);
            assert_eq!(state.decision(state.receipt(),116),Decision::NoHint);
            input(&mut source,&mut state,116);
            assert_eq!(state.decision(state.receipt(),116),Decision::Veto);
        }
        #[test]
        fn primary_idle_activity_receipts_bind_instance_and_generation() {
            let (mut source,mut first)=setup(16,1);let (mut other,mut second)=setup(16,1);
            input(&mut source,&mut first,0);let foreign=input(&mut other,&mut second,0);
            assert!(!first.observe(foreign,0));
            assert_eq!(first.decision(second.receipt(),0),Decision::Changed);
            let old=first.receipt();input(&mut source,&mut first,1);
            assert_eq!(first.decision(old,1),Decision::Changed);
            assert_eq!(first.decision(first.receipt(),1),Decision::Veto);
            assert_eq!(first.decision(first.receipt(),1),Decision::Exhausted);
        }
        #[test]
        fn primary_idle_activity_clock_and_generation_exhaustion_never_wrap() {
            let (mut source,mut state)=setup(16,3);input(&mut source,&mut state,100);let receipt=state.receipt();
            assert_eq!(state.decision(receipt,99),Decision::Exhausted);
            assert_eq!(state.decision(receipt,100),Decision::Changed);
            assert!(!state.observe(source.input(100).unwrap(),100));assert_eq!(state.decision(state.receipt(),100),Decision::Exhausted);
            let (mut source,mut state)=setup(16,3);assert!(!state.observe(source.input(u64::MAX-15).unwrap(),u64::MAX-15));
            assert!(!state.observe(source.input(u64::MAX).unwrap(),u64::MAX));assert!(!state.decision(state.receipt(),u64::MAX).withholds_idle());
            let (mut source,mut state)=setup(16,3);source.generation=u64::MAX-1;
            let last=input(&mut source,&mut state,0);assert!(source.input(1).is_none());assert_eq!(source.generation,u64::MAX);
            assert!(!state.observe(last,16));assert_eq!(state.decision(state.receipt(),16),Decision::NoHint);
            let mut source=Source::new().unwrap();assert!(source.input(100).is_some());
            assert!(source.input(99).is_none());assert!(source.input(101).is_none());
        }
        #[test]
        fn primary_idle_activity_configuration_and_no_hint_grant_no_sleep_authority() {
            let source=Source::new().unwrap();
            for (window,checks) in [(0,1),(MAX_WINDOW_NS+1,1),(1,0),(1,MAX_CHECKS+1)] {
                assert!(Grace::new(&source,window,checks).is_none());
            }
            assert!(Grace::new(&source,MAX_WINDOW_NS,MAX_CHECKS).is_some());
            assert!(!Decision::NoHint.withholds_idle());assert!(!Decision::Exhausted.withholds_idle());
            assert!(Decision::Changed.withholds_idle());assert!(Decision::Veto.withholds_idle());
        }
        #[test]
        fn primary_idle_activity_cached_publication_cannot_restart_grace() {
            let (mut source,mut state)=setup(16,1);let cached=input(&mut source,&mut state,100);
            assert_eq!(state.decision(state.receipt(),100),Decision::Veto);
            assert!(!state.observe(cached,110));assert_eq!(state.decision(state.receipt(),110),Decision::Exhausted);
            assert_eq!(state.decision(state.receipt(),116),Decision::NoHint);
            assert!(!state.observe(cached,200));assert_eq!(state.decision(state.receipt(),200),Decision::NoHint);
            let expired=source.input(117).unwrap();assert!(state.observe(expired,200));
            assert_eq!(state.decision(state.receipt(),200),Decision::NoHint);
            input(&mut source,&mut state,201);assert_eq!(state.decision(state.receipt(),201),Decision::Veto);
        }
        #[test]
        fn primary_idle_activity_delayed_burst_uses_original_receipt_time() {
            let (mut source,mut state)=setup(16,3);input(&mut source,&mut state,100);
            let pending=source.input(115).unwrap();
            assert_eq!(state.decision(state.receipt(),116),Decision::NoHint);
            assert!(state.observe(pending,120));assert_eq!(state.decision(state.receipt(),120),Decision::NoHint);
            let after_expiry=source.input(117).unwrap();assert!(state.observe(after_expiry,120));
            assert_eq!(state.decision(state.receipt(),132),Decision::Veto);
            assert_eq!(state.decision(state.receipt(),133),Decision::NoHint);
            assert!(!state.observe(pending,133));
        }
        #[test]
        fn primary_idle_activity_invalid_publication_does_not_create_activity() {
            let (mut source,mut state)=setup(16,3);let stamp=source.input(200).unwrap();
            assert!(!state.observe(stamp,100));assert_eq!(state.decision(state.receipt(),100),Decision::Exhausted);
            let (mut source,mut state)=setup(16,3);input(&mut source,&mut state,100);
            let mut broken=source.input(101).unwrap();broken.received=99;
            assert!(!state.observe(broken,101));assert_eq!(state.decision(state.receipt(),101),Decision::Exhausted);
        }
        #[test]
        fn primary_idle_activity_atomic_empty_freshness_and_budget() {
            let p=Publication::new().unwrap();let mut grace=p.grace(16,1).unwrap();
            let empty=p.admit(&mut grace,100);assert!(!empty.withholds_idle());assert!(p.unchanged(empty));
            assert!(p.publish(100));assert!(!p.unchanged(empty));
            assert!(p.admit(&mut grace,100).withholds_idle());
            let exhausted=p.admit(&mut grace,100);assert!(!exhausted.withholds_idle());assert!(p.unchanged(exhausted));
            assert!(p.publish(110));assert!(!p.unchanged(exhausted));
            assert!(!p.admit(&mut grace,110).withholds_idle()); // no refill
            assert!(!p.admit(&mut grace,116).withholds_idle());
            assert!(p.publish(116));assert!(p.admit(&mut grace,116).withholds_idle());
        }
        #[test]
        fn primary_idle_activity_atomic_inflight_torn_and_abandoned_reads() {
            let p=Publication::new().unwrap();let mut grace=p.grace(16,2).unwrap();
            let write=p.begin(100).unwrap();assert_eq!(p.snapshot(),Snapshot::Unstable);
            p.received.store(100,Ordering::SeqCst);assert_eq!(p.snapshot(),Snapshot::Unstable);
            assert!(p.admit(&mut grace,100).withholds_idle());assert!(write.commit());
            let first=p.sequence.load(Ordering::SeqCst);assert!(p.publish(101));
            assert_eq!(p.finish_snapshot(first,p.received.load(Ordering::SeqCst),p.sequence.load(Ordering::SeqCst)),Snapshot::Unstable);
            assert!(p.admit(&mut grace,101).withholds_idle());
            drop(p.begin(102).unwrap());assert_eq!(p.snapshot(),Snapshot::Disabled(p.owner));
            assert!(!p.admit(&mut grace,102).withholds_idle());
            assert!(!p.publish(103));
        }
        #[test]
        fn primary_idle_activity_atomic_wrong_source_overlap_and_stale_admission() {
            let first=Publication::new().unwrap();let other=Publication::new().unwrap();
            let mut grace=first.grace(16,1).unwrap();let empty=first.admit(&mut grace,0);
            assert!(!other.unchanged(empty));assert!(other.admit(&mut grace,0).withholds_idle());
            let write=first.begin(1).unwrap();assert!(!first.publish(2)); // no spinning/reentrant writer
            assert!(!write.commit());assert_eq!(first.snapshot(),Snapshot::Disabled(first.owner));
            assert!(!first.unchanged(empty));
        }
        #[test]
        fn primary_idle_activity_atomic_clock_epoch_and_timestamp_exhaustion() {
            let p=Publication::new().unwrap();assert!(p.publish(100));assert!(!p.publish(99));
            assert_eq!(p.snapshot(),Snapshot::Disabled(p.owner));assert!(!p.publish(101));
            let p=Publication::new().unwrap();p.sequence.store(u64::MAX-3,Ordering::SeqCst);
            assert!(p.publish(1));assert_eq!(p.sequence.load(Ordering::SeqCst),u64::MAX-1);
            assert!(!p.publish(2));assert_eq!(p.sequence.load(Ordering::SeqCst),u64::MAX-1);
            let mut grace=p.grace(16,1).unwrap();assert!(!p.admit(&mut grace,2).withholds_idle());
            let p=Publication::new().unwrap();let mut grace=p.grace(16,1).unwrap();
            assert!(p.publish(u64::MAX-15));assert!(!p.admit(&mut grace,u64::MAX-15).withholds_idle());
            let p=Publication::new().unwrap();let mut grace=p.grace(16,1).unwrap();assert!(p.publish(200));
            assert!(!p.admit(&mut grace,199).withholds_idle()); // future/clock-invalid receipt disables only hint
            assert!(!p.admit(&mut grace,201).withholds_idle());
        }
        #[test]
        fn primary_idle_activity_atomic_delayed_receipt_never_refreshes_time() {
            let p=Publication::new().unwrap();let mut grace=p.grace(16,3).unwrap();assert!(p.publish(100));
            assert!(p.admit(&mut grace,100).withholds_idle());assert!(p.publish(115));
            assert!(!p.admit(&mut grace,120).withholds_idle()); // belongs to expired 100..116 window
            assert!(p.publish(117));assert!(p.admit(&mut grace,120).withholds_idle());
            assert!(!p.admit(&mut grace,133).withholds_idle()); // 117+16, not 120+16
            assert!(!p.admit(&mut grace,200).withholds_idle()); // cached publication cannot reopen
        }
        #[test]
        fn primary_idle_activity_atomic_concurrent_pairs_are_coherent() {
            use std::sync::Arc;
            let p=Arc::new(Publication::new().unwrap());let producer=Arc::clone(&p);
            let worker=std::thread::spawn(move || {for n in 1..=10_000 {assert!(producer.publish(n*11));}});
            let mut previous=0;
            while !worker.is_finished() {
                if let Snapshot::Input(input)=p.snapshot() {
                    assert_eq!(input.received,input.generation*11);assert!(input.generation>=previous);previous=input.generation;
                }
            }
            worker.join().unwrap();let Snapshot::Input(last)=p.snapshot() else {panic!("missing committed input");};
            assert_eq!(last.generation,10_000);assert_eq!(last.received,110_000);
        }
        #[test]
        fn primary_idle_activity_dispatcher_requires_existing_foreground_admission() {
            assert!(foreground_admitted(false,0,0,false));
            for (poisoned,irq,work,lease) in [(true,0,0,false),(false,1,0,false),(false,0,1,false),(false,0,0,true)] {
                assert!(!foreground_admitted(poisoned,irq,work,lease));
            }
        }
    }
}

/// Original pre-drain observations. Advancing foreground `seen` cannot erase
/// an IRQ that arrived after this receipt. These scalars grant no route access.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrimaryIdleEvents { registration: usize, sci: Option<u64>, timer: u64 }

impl PrimaryIdleEvents {
    fn unchanged(self,current:Self,pending:usize,irq_depth:usize,work_depth:usize,drained:bool)->bool {
        self==current && pending==0 && irq_depth==0 && work_depth==0 && drained
    }
}

pub(crate) struct PrimaryIdleLease { owner:usize, generation:u64 }

pub(crate) struct IdleTimerState { owner:usize, generation:u64, active:Option<u64> }

impl Default for IdleTimerState {
    fn default()->Self {
        static NEXT:AtomicUsize=AtomicUsize::new(1);
        let owner=NEXT.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1))
            .expect("idle timer owner identities exhausted");
        Self {owner,generation:0,active:None}
    }
}

impl IdleTimerState {
    pub(crate) fn active(&self)->bool {self.active.is_some()}
    pub(crate) fn begin(&mut self)->Result<PrimaryIdleLease> {
        if self.active() {return Err(HostError::Denied);}
        let generation=self.generation.checked_add(1).ok_or(HostError::Denied)?;
        self.generation=generation;self.active=Some(generation);
        Ok(PrimaryIdleLease {owner:self.owner,generation})
    }
    pub(crate) fn matches(&self,lease:&PrimaryIdleLease)->bool {self.owner==lease.owner && self.active==Some(lease.generation)}
    pub(crate) fn finish(&mut self,lease:PrimaryIdleLease)->Result<()> {
        if !self.matches(&lease) {return Err(HostError::Denied);}
        self.active=None;Ok(())
    }
}

/// First failed native allocation; retained even if later calls succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocationFailure {
    pub reason: AllocationFailureReason,
    pub requested_bytes: usize,
    pub live_allocations: usize,
    pub ledger_capacity: usize,
    pub heap_used_bytes: usize,
    pub heap_capacity_bytes: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocationFailureReason {
    /// Fallible ledger reservation failed (metadata heap exhaustion or overflow).
    LedgerCapacity,
    Layout,
    Heap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    start: u64,
    end: u64,
}
impl Span {
    pub fn new(start: u64, bytes: u64) -> Result<Self> {
        let end = start.checked_add(bytes).ok_or(HostError::Invalid)?;
        if bytes == 0 {
            return Err(HostError::Invalid);
        }
        Ok(Self { start, end })
    }
    pub fn bytes(self) -> u64 {
        self.end - self.start
    }
    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
    pub fn pages(self) -> Result<Self> {
        let start = self.start & !4095;
        let end = self.end.checked_add(4095).ok_or(HostError::Invalid)? & !4095;
        Self::new(start, end - start)
    }
}
/// Authenticate all page backing, not only the bytes named by an AML request.
pub(crate) fn authorize_pages(
    request: Span,
    allowed: impl Iterator<Item = Span>,
    excluded: impl Iterator<Item = Span>,
) -> Result<Span> {
    let pages = request.pages()?;
    if !allowed.into_iter().any(|r| r.contains(pages))
        || excluded.into_iter().any(|r| r.overlaps(pages))
    {
        return Err(HostError::Denied);
    }
    Ok(pages)
}
#[derive(Debug)]
pub(crate) struct SemaphoreState {
    units: u32,
    waiters: usize,
}
impl SemaphoreState {
    pub(crate) fn new(units: u32) -> Self {
        Self { units, waiters: 0 }
    }
    pub(crate) fn take(&mut self) -> bool {
        if self.units == 0 {
            false
        } else {
            self.units -= 1;
            true
        }
    }
    pub(crate) fn signal(&mut self) -> Result<()> {
        self.units = self.units.checked_add(1).ok_or(HostError::NoMemory)?;
        Ok(())
    }
    pub(crate) fn enter_wait(&mut self) -> Result<()> {
        self.waiters = self.waiters.checked_add(1).ok_or(HostError::NoMemory)?;
        Ok(())
    }
    pub(crate) fn leave_wait(&mut self) {
        self.waiters = self.waiters.checked_sub(1).expect("waiter accounting");
    }
    pub(crate) fn releasable(&self) -> Result<()> {
        if self.waiters == 0 {
            Ok(())
        } else {
            Err(HostError::Denied)
        }
    }
}
extern crate alloc;
/// Metadata is owned by the permanent Host, independently of client allocations.
/// Callers hold the dedicated allocation mutex across reserve/record/remove.
/// Reserve may take the heap lock; record/remove never allocate.
pub(crate) struct AllocationLedger(alloc::vec::Vec<(usize, usize)>);
impl AllocationLedger {
    pub(crate) const fn new() -> Self { Self(alloc::vec::Vec::new()) }
    pub(crate) fn reserve(&mut self, additional: usize) -> Result<()> {
        self.0.try_reserve(additional).map_err(|_| HostError::NoMemory)
    }
    pub(crate) fn record(&mut self, pointer: usize, bytes: usize) {
        assert!(self.0.len() < self.0.capacity(), "unreserved allocation record");
        self.0.push((pointer, bytes));
    }
    pub(crate) fn remove(&mut self, pointer: usize, bytes: usize) -> Result<()> {
        let index = self.0.iter().position(|entry| *entry == (pointer, bytes))
            .ok_or(HostError::Invalid)?;
        self.0.swap_remove(index);
        Ok(())
    }
    pub(crate) fn len(&self) -> usize { self.0.len() }
    pub(crate) fn capacity(&self) -> usize { self.0.capacity() }
}
/// Never-reused IDs prevent stale handles from aliasing recycled storage.
pub(crate) struct Pool<T, const N: usize> {
    slots: [Option<(NonZeroUsize, T)>; N],
    next: usize,
}
impl<T, const N: usize> Pool<T, N> {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { None }; N],
            next: 1,
        }
    }
    pub(crate) fn available(&self) -> Result<()> {
        if self.next == 0 || !self.slots.iter().any(Option::is_none) {
            Err(HostError::NoMemory)
        } else {
            Ok(())
        }
    }
    pub(crate) fn insert(&mut self, value: T) -> Result<NonZeroUsize> {
        self.available()?;
        let id = NonZeroUsize::new(self.next).ok_or(HostError::NoMemory)?;
        self.next = self.next.checked_add(1).unwrap_or(0);
        *self.slots.iter_mut().find(|s| s.is_none()).unwrap() = Some((id, value));
        Ok(id)
    }
    pub(crate) fn get(&self, id: NonZeroUsize) -> Result<&T> {
        self.iter()
            .find_map(|(key, value)| (key == id).then_some(value))
            .ok_or(HostError::Invalid)
    }
    pub(crate) fn get_mut(&mut self, id: NonZeroUsize) -> Result<&mut T> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|(key, _)| *key == id)
            .map(|(_, v)| v)
            .ok_or(HostError::Invalid)
    }
    pub(crate) fn remove(&mut self, id: NonZeroUsize) -> Result<T> {
        self.slots
            .iter_mut()
            .find(|s| s.as_ref().is_some_and(|(key, _)| *key == id))
            .and_then(Option::take)
            .map(|(_, v)| v)
            .ok_or(HostError::Invalid)
    }
    fn iter(&self) -> impl Iterator<Item = (NonZeroUsize, &T)> {
        self.slots.iter().flatten().map(|(id, v)| (*id, v))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sci {
    pub request: u32,
    pub gsi: u32,
    pub trigger: aluminos_platform::Trigger,
    pub polarity: aluminos_platform::Polarity,
}
#[derive(Debug, PartialEq, Eq)]
pub enum InitError {
    Firmware,
    WritableFacsRequired(u64),
    Capacity,
    Resource,
    Clock,
}
/// Pure firmware preflight: global-lock atomics bypass Host::memory_write.
#[cfg(test)]
pub fn firmware_policy(fadt: &[u8], madt: &[u8]) -> core::result::Result<Option<Sci>, InitError> {
    if let Some(address) =
        aluminos_acpi::shared_firmware_address(fadt).map_err(|_| InitError::Firmware)?
    {
        return Err(InitError::WritableFacsRequired(address));
    }
    sci_route(fadt, madt)
}
fn sci_route(fadt: &[u8], madt: &[u8]) -> core::result::Result<Option<Sci>, InitError> {
    use aluminos_acpi::interrupts::{Entry, Madt};
    use aluminos_platform::{Polarity, Trigger};
    aluminos_acpi::parse_psci(fadt).map_err(|_| InitError::Firmware)?;
    let fadt = &fadt[..u32::from_le_bytes(fadt[4..8].try_into().unwrap()) as usize];
    let flags = u32::from_le_bytes(fadt[112..116].try_into().unwrap());
    if flags & (1 << 20) != 0 {
        return Ok(None);
    }
    let request = u16::from_le_bytes([fadt[46], fadt[47]]) as u32;
    if request == 0 {
        return Err(InitError::Firmware);
    }
    let mut sci = Sci {
        request,
        gsi: request,
        trigger: Trigger::Level,
        polarity: Polarity::Low,
    };
    let mut found = false;
    for entry in Madt::parse(madt)
        .map_err(|_| InitError::Firmware)?
        .entries()
    {
        if let Entry::SourceOverride {
            bus,
            source,
            gsi,
            flags,
        } = entry
        {
            if source as u32 != request {
                continue;
            }
            if found || bus != 0 || flags & !15 != 0 {
                return Err(InitError::Firmware);
            }
            found = true;
            sci.gsi = gsi;
            sci.polarity = match flags & 3 {
                0 | 3 => Polarity::Low,
                1 => Polarity::High,
                _ => return Err(InitError::Firmware),
            };
            sci.trigger = match (flags >> 2) & 3 {
                0 | 3 => Trigger::Level,
                1 => Trigger::Edge,
                _ => return Err(InitError::Firmware),
            };
        }
    }
    Ok(Some(sci))
}

/// Every Host operation, including already-issued Device/Bar handles, passes here.
pub(crate) fn require_healthy_host(poisoned: bool) {
    assert!(!poisoned, "poisoned bootstrap Host");
}

/// Retained claim policy shared by native admission and architecture tests.
#[derive(Clone, Copy)]
pub(crate) struct DeviceBar {
    pub(crate) physical: Span,
    pub(crate) lease: Option<NonZeroUsize>,
    pub(crate) prefetchable: bool,
}
impl DeviceBar {
    pub(crate) fn wc_span(self,offset:u64,bytes:u64)->Result<Span> {
        if !self.prefetchable || (self.physical.start|offset|bytes)&4095!=0 {
            return Err(HostError::Denied);
        }
        bar_window_span(self.physical,offset,bytes,u64::MAX/4096)
    }
}
/// One-way runtime authority. The caller authenticates CPU identity; no integer
/// supplied by a driver can move a published home. Poison never reopens.
pub(crate) struct RuntimeHome(AtomicUsize);
impl RuntimeHome {
    pub(crate) const fn new() -> Self { Self(AtomicUsize::new(0)) }
    pub(crate) fn boot(&self) -> bool { self.0.load(Ordering::Acquire) == 0 }
    pub(crate) fn publish(&self, home: usize, cpus: usize) -> Result<()> {
        if cpus == 0 || cpus > 64 || home >= cpus { return Err(HostError::Denied); }
        self.0.compare_exchange(0, home + 1, Ordering::Release, Ordering::Relaxed)
            .map(|_| ()).map_err(|_| HostError::Denied)
    }
    pub(crate) fn allowed(&self, cpu: Option<usize>) -> bool {
        cpu.is_some_and(|cpu| cpu < 64 && self.0.load(Ordering::Acquire) == cpu + 1)
    }
    pub(crate) fn quarantine(&self) { self.0.store(usize::MAX, Ordering::Release); }
}
pub(crate) struct FunctionClaim {
    pub(crate) parent: Option<NonZeroUsize>,
    pub(crate) config: Span,
    pub(crate) lease: NonZeroUsize,
    pub(crate) bars: [Option<DeviceBar>; 6],
    pub(crate) quarantine_windows: [Option<Span>; aluminos_acpi::pci::CRS_WINDOWS],
    pub(crate) healthy: bool,
    pub(crate) runtime_transferred: bool,
    pub(crate) memory_enabled: bool,
    pub(crate) borrowed_bars: u8,
}
impl FunctionClaim {
    /// A sibling may reuse only the bridge retained by this exact live function.
    pub(crate) fn retained_parent(&self, expected: Span) -> Result<NonZeroUsize> {
        if !self.healthy || self.config != expected { return Err(HostError::Denied); }
        self.parent.ok_or(HostError::Denied)
    }

    pub(crate) fn accessible_bar(&self, index: u8) -> Result<DeviceBar> {
        if !self.healthy || self.runtime_transferred || !self.memory_enabled
            || index >= 6 || self.borrowed_bars & (1 << index) == 0 {
            return Err(HostError::Denied);
        }
        self.bars[index as usize].ok_or(HostError::Invalid)
    }

    pub(crate) fn borrow_bar(&mut self, index: u8) -> Result<u64> {
        if !self.healthy || self.runtime_transferred {
            return Err(HostError::Denied);
        }
        let b = self
            .bars
            .get(index as usize)
            .and_then(|b| *b)
            .ok_or(HostError::Invalid)?;
        let bit = 1 << index;
        if self.borrowed_bars & bit != 0 {
            return Err(HostError::Denied);
        }
        self.borrowed_bars |= bit;
        Ok(b.physical.bytes())
    }
    pub(crate) fn release_bar(&mut self, index: u8) {
        // A stale affine handle cannot release the frozen runtime reservation.
        if self.runtime_transferred { return; }
        assert!(
            index < 6 && self.borrowed_bars & (1 << index) != 0,
            "BAR borrow ownership"
        );
        self.borrowed_bars &= !(1 << index);
    }
    pub(crate) fn conflicts(&self, span: Span) -> bool {
        self.config.overlaps(span)
            || self
                .bars
                .iter()
                .flatten()
                .any(|b| b.physical.overlaps(span))
            || (!self.healthy
                && self
                    .quarantine_windows
                    .iter()
                    .flatten()
                    .any(|w| w.overlaps(span)))
    }
}

#[cfg(not(test))]
pub use native::{BootstrapHost, Config};
#[cfg(not(test))]
pub(crate) use native::{FunctionToken, RuntimeDevice, read as read_mmio, write as write_mmio};
#[cfg(not(test))]
pub(crate) mod native {
    include!(concat!(env!("ALUMINOS_ARCH_DIR"), "/acpi_service.rs"));
    use super::*;
    use crate::{
        arch::{
            interrupt::Barrier,
            memory::Active,
            runtime::{Binding, PortRange, Runtime},
        },
        boot_memory::Image,
        heap::BootstrapHeap,
    };
    use aluminos_acpi::{Acpi, host::*, pci::Mcfg};
    use aluminos_memory::{
        Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
    };
    use aluminos_platform::{OrderingBackend, work::WorkQueue};
    use core::{
        alloc::{GlobalAlloc, Layout},
        cell::UnsafeCell,
        ptr::NonNull,
    };
    const OBJECTS: usize = 256;
    /// All slices describe authenticated, permanently retained resources, not
    /// permissions inferred from firmware's request alone. See unsafe new.
    pub struct Config {
        pub entries: &'static [&'static limine::memmap::Entry],
        pub shared_firmware: Option<aluminos_acpi::SharedFirmware>,
        pub image: Image,
        pub aperture: VirtRange,
        pub mmio: &'static [Span],
        pub excluded_devices: &'static [Span],
        pub boot_framebuffer: Option<Span>,
        pub ports: &'static [Span],
        pub excluded_ports: &'static [Span],
    }
    #[derive(Clone, Copy)]
    struct CachedMap {
        physical: Span,
        virtual_start: u64,
        kind: MemoryKind,
    }
    #[derive(Clone, Copy)]
    struct Lease {
        pointer: usize,
        physical: Span,
    }
    struct Port {
        span: Span,
        range: PortRange<Span>,
    }
    struct Irq {
        binding: Binding,
        callback: Option<InterruptHandler>,
        seen: u64,
        running: bool,
    }
    struct State {
        runtime: &'static mut Runtime,
        config: Config,
        retained: [Option<Span>; 256],
        hhdm: u64,
        ecam: [Option<Span>; 64],
        // Owned MCFG bytes avoid retaining a borrow of Acpi across transition.
        mcfg: [u8; 44 + 64 * 16],
        mcfg_len: usize,
        sci: Option<Sci>,
        irq: Option<Irq>,
        irq_id: usize,
        maps: alloc::vec::Vec<Option<CachedMap>>,
        its_claim: Option<Span>,
        remappers: alloc::vec::Vec<(Span, NonZeroUsize, Option<(u8,usize,u64)>)>,
        next_va: u64,
        leases: Pool<Lease, OBJECTS>,
        pci: Pool<NonZeroUsize, OBJECTS>,
        devices: Pool<FunctionClaim, 32>,
        pci_owners: [Option<u32>; 32],
        ports: Pool<Port, OBJECTS>,
        semaphores: Pool<SemaphoreState, OBJECTS>,
        locks: Pool<Option<usize>, OBJECTS>,
        work: WorkQueue<Work, OBJECTS>,
        work_depth: usize,
        irq_depth: usize,
        poisoned: bool,

        idle_timer: IdleTimerState,

        idle_activity: primary_idle_activity::Grace,
    }
    struct HeapState {
        allocations: AllocationLedger,
        failure: Option<AllocationFailure>,
    }
    /// Shared allocator bridge; no device or mutable Runtime reference.
    pub(crate) struct HostHeap {
        heap: &'static BootstrapHeap,
        state: spin::Mutex<HeapState>,
    }
    impl HostHeap {
        pub(crate) const fn new(heap: &'static BootstrapHeap) -> Self {
            Self { heap, state: spin::Mutex::new(HeapState {
                allocations: AllocationLedger::new(), failure: None,
            }) }
        }
        pub(crate) fn allocate(&self, bytes: usize) -> Result<NonNull<u8>> {
            let mask = disable_mask();
            let mut state = self.state.lock();
            let attempt = (|| {
                state.allocations.reserve(1).map_err(|_| AllocationFailureReason::LedgerCapacity)?;
                let layout = Layout::from_size_align(bytes.max(1), 16).map_err(|_| AllocationFailureReason::Layout)?;
                // SAFETY: initialized retained global heap, valid Layout; the
                // returned exclusive allocation is recorded before publication.
                let pointer = NonNull::new(unsafe { self.heap.alloc(layout) }).ok_or(AllocationFailureReason::Heap)?;
                state.allocations.record(pointer.as_ptr() as usize, bytes);
                Ok(pointer)
            })();
            if let Err(reason) = attempt {
                if state.failure.is_none() {
                    state.failure = Some(AllocationFailure {
                        reason, requested_bytes: bytes,
                        live_allocations: state.allocations.len(),
                        ledger_capacity: state.allocations.capacity(),
                        heap_used_bytes: self.heap.used_bytes(),
                        heap_capacity_bytes: self.heap.capacity_bytes(),
                    });
                }
            }
            drop(state);
            restore_mask(mask).expect("Host heap mask restore");
            attempt.map_err(|_| HostError::NoMemory)
        }
        /// # Safety
        /// Caller ends every access/borrow to this exact live foreign allocation.
        pub(crate) unsafe fn free(&self, pointer: NonNull<u8>, bytes: usize) {
            let mask = disable_mask();
            let mut state = self.state.lock();
            state.allocations.remove(pointer.as_ptr() as usize, bytes).expect("free layout/ownership mismatch");
            // SAFETY: exact ledger ownership plus caller's relinquished access.
            unsafe { self.heap.dealloc(pointer.as_ptr(), Layout::from_size_align(bytes.max(1), 16).expect("live layout")); }
            drop(state);
            restore_mask(mask).expect("Host heap mask restore");
        }
        pub(crate) fn failure(&self) -> Option<AllocationFailure> { self.state.lock().failure }
        pub(crate) fn live_allocations(&self) -> usize { self.state.lock().allocations.len() }
    }
    fn is_recoverable_mapping_oom(error: &crate::arch::runtime::Error) -> bool {
        matches!(
            error,
            crate::arch::runtime::Error::OwnedMemory(inner)
                if crate::arch::memory::is_recoverable_table_growth(inner)
        )
    }
    /// Only the successful Host claim path can construct this affine authority.
    pub(crate) struct FunctionToken(NonZeroUsize);
    pub struct BootstrapHost {
        active: crate::arch::memory::host::HostMappings,
        state: UnsafeCell<State>,
        admission: HostAdmission,
        counter: Option<crate::arch::time::CounterReader>,

        activity: primary_idle_activity::Publication,
        heap: HostHeap,
        thread_anchor: u8,
    }
    // SAFETY: unsafe new restricts every caller to the permanent sole bootstrap
    // execution thread, except mask/owned-mapping/counter/heap/activity-publication methods which borrow no State and use
    // the independently admitted CPU-local adapter. Assembly IRQs touch atomic counters only, never this
    // object/heap. Atomic acquire/release admission grants the sole mutable State
    // borrow and rejects reentrancy rather than spinning with an alias. Foreign
    // callbacks run only after dropping that borrow and admission guard. Runtime
    // masks retain real affine CPU state; no flags or thread scheduler are forged.
    // ARM counter reads use a checked immutable capability. Shared mapping/counter
    // calls observe atomic health; only CPU0 observes device reentry/callback flags.
    unsafe impl Sync for BootstrapHost {}
    impl BootstrapHost {
        /// Nonpanicking context query for foreign entry. The caller first checks
        /// the platform's installed CPU/IRQ context. This rejects mutable Host
        /// reentry and deferred SCI/work callbacks without invoking `with` or
        /// touching the allocator. Existing foreground allocation masks are OK.
        pub fn foreground_available(&self) -> bool {
            // Every State transaction publishes these exact predicates before
            // releasing admission. No State reference, allocation or scheduling.
            self.admission.foreground_available()
        }
        /// # Safety
        /// Heap is the initialized global allocator (also used for fallible ledger
        /// growth); Runtime and Active are the same tested permanent
        /// owners and are never otherwise accessed. Leak this Host before install.
        /// State/device operations remain on the sole bootstrap CPU: no migration,
        /// ISR/fault Host calls, reentrant heap users or callbacks
        /// outside dispatch. Mask/owned-mapping/counter/heap methods may run on independently
        /// admitted CPUs; they never borrow device State or its Runtime.
        /// Entries enumerate ALL physical RAM including unmapped RAM. Image and
        /// firmware reservations are complete. Device exclusions include Runtime
        /// controllers, serial, framebuffer and all existing device claims. Port
        /// exclusions include legacy PIC/serial/config and all retained claims.
        /// MMIO/port allowlists come from validated resources and permit exact
        /// requested widths/side effects. Aperture is exclusively reserved unused
        /// VA, disjoint from every current/future owner. No live display borrow.
        /// All referenced owners/backing/slices remain live on every failure.
        /// SharedFirmware, if supplied, is the early unique authenticated FACS
        /// claim. The whole page backing must have been classified RW/NX Normal
        /// before takeover, without immutable aliases; contains_normal_ram checks
        /// actual inspected owner coverage, not just the descriptor. No Rust byte
        /// references to those shared pages may exist. Firmware-shared atomics
        /// are permitted only through this retained mapping; other firmware is RO.
        pub unsafe fn new(
            heap: &'static BootstrapHeap,
            active: &'static mut Active,
            runtime: &'static mut Runtime,
            frames: &'static crate::frame_owner::Frames,
            acpi: &Acpi,
            config: Config,
        ) -> core::result::Result<Self, InitError> {
            let selected = aluminos_acpi::shared_firmware_address(acpi.fadt())
                .map_err(|_| InitError::Firmware)?;
            match (selected, config.shared_firmware.as_ref()) {
                (Some(address), Some(owner)) => {
                    let pages = owner.pages();
                    if Some(pages) != acpi.shared_firmware_pages()
                        || pages.facs_physical() != address
                        || pages.hhdm_offset() != acpi.hhdm_offset()
                    {
                        return Err(InitError::Resource);
                    }
                    let range =
                        PhysRange::new(PhysAddr::new(pages.physical_start()), pages.byte_length())
                            .map_err(|_| InitError::Resource)?;
                    if !active.contains_normal_ram(range, acpi.hhdm_offset()) {
                        return Err(InitError::WritableFacsRequired(address));
                    }
                }
                (Some(address), None) => return Err(InitError::WritableFacsRequired(address)),
                (None, Some(_)) => return Err(InitError::Resource),
                (None, None) => {}
            }
            let sci = sci_route(acpi.fadt(), acpi.madt())?;
            let regions = acpi.retained_regions().ok_or(InitError::Resource)?;
            let mut retained = [None; 256];
            for (i, r) in regions.iter().enumerate() {
                *retained.get_mut(i).ok_or(InitError::Capacity)? =
                    Some(Span::new(r.start, r.length).map_err(|_| InitError::Resource)?);
            }
            let parsed = Mcfg::parse(acpi.mcfg()).map_err(|_| InitError::Firmware)?;
            let mut ecam = [None; 64];
            for (i, a) in parsed.allocations().enumerate() {
                *ecam.get_mut(i).ok_or(InitError::Capacity)? = Some(
                    Span::new(
                        a.base + ((a.start_bus as u64) << 20),
                        ((a.end_bus as u64 - a.start_bus as u64) + 1) << 20,
                    )
                    .map_err(|_| InitError::Resource)?,
                );
            }
            let mut mcfg = [0; 44 + 64 * 16];
            let mcfg_len = acpi.mcfg().len();
            mcfg.get_mut(..mcfg_len)
                .ok_or(InitError::Capacity)?
                .copy_from_slice(acpi.mcfg());
            runtime.now_ns().map_err(|_| InitError::Clock)?;
            if config.entries.is_empty() || config.image.virtual_end <= config.image.virtual_start {
                return Err(InitError::Resource);
            }
            for e in config.entries {
                Span::new(e.base, e.length).map_err(|_| InitError::Resource)?;
            }
            for p in config.ports.iter().chain(config.excluded_ports) {
                if p.end > 65536 {
                    return Err(InitError::Resource);
                }
            }
            Span::new(
                config.image.physical,
                config.image.virtual_end - config.image.virtual_start,
            )
            .map_err(|_| InitError::Resource)?;
            let next_va = config.aperture.start().get();

            let activity=primary_idle_activity::Publication::new().ok_or(InitError::Capacity)?;

            let idle_activity=activity.grace(primary_idle_activity::MAX_WINDOW_NS,primary_idle_activity::MAX_CHECKS)
                .ok_or(InitError::Capacity)?;
            // SAFETY: Host construction permanently consumes the sole Active
            // borrow after all bootstrap users finish; only CPU0 is admitted yet.
            let active = unsafe { crate::arch::memory::host::HostMappings::new(active, runtime, frames) }
                .map_err(|_| InitError::Resource)?;
            Ok(Self {
                active,
                heap: HostHeap::new(heap),
                admission: HostAdmission::new(),
                counter: runtime.counter_reader(),

                activity,
                thread_anchor: 0,
                state: UnsafeCell::new(State {
                    runtime,
                    config,
                    retained,
                    hhdm: acpi.hhdm_offset(),
                    ecam,
                    mcfg,
                    mcfg_len,
                    sci,
                    irq: None,
                    irq_id: 0,
                    maps: alloc::vec::Vec::new(),
                    its_claim: None,
                    remappers: alloc::vec::Vec::new(),
                    next_va,
                    leases: Pool::new(),
                    pci: Pool::new(),
                    devices: Pool::new(),
                    pci_owners: [None; 32],
                    ports: Pool::new(),
                    semaphores: Pool::new(),
                    locks: Pool::new(),
                    work: WorkQueue::new(),
                    work_depth: 0,
                    irq_depth: 0,
                    poisoned: false,

                    idle_timer: IdleTimerState::default(),

                    idle_activity,
                }),
            })
        }
        /// Numeric translation under authenticated live mapping ownership.
        /// The caller must separately retain allocation lifetime for DMA.
        pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)
            -> Result<Option<aluminos_memory::PhysAddr>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.normal_physical_extent(address,bytes).map_err(|_|HostError::Denied)
        }
        pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr)
            -> Result<aluminos_memory::PhysAddr> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.normal_physical(address).map_err(|_| HostError::Denied)?.ok_or(HostError::Denied)
        }
        pub(super) fn with_display<R>(&self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R)
            -> core::result::Result<R, crate::arch::memory::Error> {
            self.with(|_| self.active.with_display(operation))
        }
        /// Present a caller-owned frame under exclusive Host state admission.
        /// No rendering, allocation, callback, or display writer escapes this call.
        pub fn present_frame(&self, frame:&aluminos_scene::Frame) -> core::result::Result<(), aluminos_display::Error> {
            self.with_display(|display| display.present(frame)).map_err(|_| aluminos_display::Error::Device)?
        }
        /// Native whole-allocation virtual view; all POSIX policy stays outside Host.
        pub fn reserve_owned(&self, bytes: u64, alignment: u64) -> Result<crate::arch::memory::owned::OwnedReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: reserve-owned-denied cpu={cpu} bytes={bytes} align={alignment}"
                ));
                return Err(HostError::Denied);
            }
            // Finite VA admission failure is recoverable. Unexpected native
            // table failures already poison the independently owned service.
            self.active.reserve(bytes, alignment).map_err(|error| {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: reserve-owned-err bytes={bytes} align={alignment} err={error:?}"
                ));
                HostError::Denied
            })
        }
        pub fn reserve_owned_at(&self, address: u64, bytes: u64) -> Result<crate::arch::memory::owned::OwnedReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.reserve_at(address, bytes).map_err(|_| HostError::Denied)
        }
        pub fn commit_owned(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, pages: crate::frame_owner::Pages<'static>) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.commit(owner, offset, pages).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("commit-owned error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("commit-owned error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn commit_owned_huge(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, pages: crate::frame_owner::Pages<'static>) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.commit_huge(owner, offset, pages).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("commit-owned-huge error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("commit-owned-huge error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn commit_shared_owned(
            &self,
            owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64,
            extent: alloc::sync::Arc<crate::arch::memory::owned::SharedPhysExtent>,
            phys_offset: u64,
            bytes: u64,
            access: crate::arch::memory::owned::ReservationAccess,
            huge: bool,
        ) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.commit_shared(owner, offset, extent, phys_offset, bytes, access, huge).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("commit-shared-owned error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("commit-shared-owned error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn commit_shared_owned_batch(
            &self,
            owner: &mut crate::arch::memory::owned::OwnedReservation,
            specs: alloc::vec::Vec<(
                u64,
                alloc::sync::Arc<crate::arch::memory::owned::SharedPhysExtent>,
                u64,
                u64,
                crate::arch::memory::owned::ReservationAccess,
                bool,
            )>,
        ) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.commit_shared_batch(owner, specs).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("commit-shared-batch error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("commit-shared-batch error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn commit_owned_batch(
            &self,
            owner: &mut crate::arch::memory::owned::OwnedReservation,
            specs: alloc::vec::Vec<(u64, crate::frame_owner::Pages<'static>, bool)>,
        ) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.commit_owned_batch(owner, specs).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("commit-owned-batch error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("commit-owned-batch error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn protect_reserved(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64, access: crate::arch::memory::owned::ReservationAccess) -> Result<()> {
            self.protect_reserved_masked(owner, offset, bytes, access, u64::MAX)
        }
        pub fn protect_reserved_masked(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64, access: crate::arch::memory::owned::ReservationAccess, cpu_mask: u64) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.protect_reservation_masked(owner, offset, bytes, access, cpu_mask).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("protect-reserved error={error:?} off={offset:#x} bytes={bytes:#x} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("protect-reserved error={error:?} off={offset:#x} bytes={bytes:#x} tables={used}/{cap}"));
                HostError::Denied
            })
        }
        pub fn protect_reserved_dynamic(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64, access: crate::arch::memory::owned::ReservationAccess, cpu_mask: &core::sync::atomic::AtomicU64) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.protect_reservation_dynamic(owner, offset, bytes, access, cpu_mask).map_err(|_| HostError::Denied)
        }
        pub fn decommit_owned(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64) -> Result<crate::arch::memory::owned::RetiredReservation> {
            self.decommit_owned_masked(owner, offset, bytes, u64::MAX)
        }
        pub fn decommit_owned_masked(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64, cpu_mask: u64) -> Result<crate::arch::memory::owned::RetiredReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.decommit_masked(owner, offset, bytes, cpu_mask).map_err(|_| HostError::Denied)
        }
        #[allow(dead_code)]
        pub fn decommit_owned_dynamic(&self, owner: &mut crate::arch::memory::owned::OwnedReservation,
            offset: u64, bytes: u64, cpu_mask: &core::sync::atomic::AtomicU64) -> Result<crate::arch::memory::owned::RetiredReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.decommit_dynamic(owner, offset, bytes, cpu_mask).map_err(|_| HostError::Denied)
        }
        pub fn retire_reserved(&self, owner: crate::arch::memory::owned::OwnedReservation)
            -> Result<crate::arch::memory::owned::RetiredReservation> {
            self.retire_reserved_masked(owner, u64::MAX)
        }
        pub fn retire_reserved_masked(&self, owner: crate::arch::memory::owned::OwnedReservation, cpu_mask: u64)
            -> Result<crate::arch::memory::owned::RetiredReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.retire_masked(owner, cpu_mask).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("retire-reserved error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("retire-reserved error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        #[allow(dead_code)]
        pub fn retire_reserved_dynamic(&self, owner: crate::arch::memory::owned::OwnedReservation, cpu_mask: &core::sync::atomic::AtomicU64)
            -> Result<crate::arch::memory::owned::RetiredReservation> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.retire_dynamic(owner, cpu_mask).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("retire-reserved error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("retire-reserved error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        #[allow(dead_code)]
        pub fn retire_reserved_batch(
            &self,
            owners: &mut alloc::vec::Vec<crate::arch::memory::owned::OwnedReservation>,
        ) -> Result<alloc::vec::Vec<crate::arch::memory::owned::RetiredReservation>> {
            self.retire_reserved_batch_masked(owners, u64::MAX)
        }
        pub fn retire_reserved_batch_deferred(
            &self,
            owners: &mut alloc::vec::Vec<crate::arch::memory::owned::OwnedReservation>,
        ) -> Result<alloc::vec::Vec<crate::arch::memory::owned::RetiredReservation>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.retire_batch_deferred(owners).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("retire-reserved-deferred error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("retire-reserved-deferred error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        pub fn flush_deferred_retires(
            &self,
        ) -> Result<alloc::vec::Vec<crate::arch::memory::owned::RetiredReservation>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.flush_deferred_retires().map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("flush-deferred-retires error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("flush-deferred-retires error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        pub fn retire_reserved_batch_masked(
            &self,
            owners: &mut alloc::vec::Vec<crate::arch::memory::owned::OwnedReservation>,
            cpu_mask: u64,
        ) -> Result<alloc::vec::Vec<crate::arch::memory::owned::RetiredReservation>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.retire_batch_masked(owners, cpu_mask).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("retire-reserved-batch error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("retire-reserved-batch error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        #[allow(dead_code)]
        pub fn retire_reserved_batch_dynamic(
            &self,
            owners: &mut alloc::vec::Vec<crate::arch::memory::owned::OwnedReservation>,
            cpu_mask: &core::sync::atomic::AtomicU64,
        ) -> Result<alloc::vec::Vec<crate::arch::memory::owned::RetiredReservation>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) { return Err(HostError::Denied); }
            self.active.retire_batch_dynamic(owners, cpu_mask).map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("retire-reserved-batch error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("retire-reserved-batch error={error:?} tables={used}/{cap}"));
                self.admission.poison();
                HostError::Denied
            })
        }
        pub(crate) fn mapping_metrics(&self) -> [u64;7] { self.active.metrics() }
        pub(crate) fn table_pages(&self) -> (usize, usize) { self.active.table_pages() }
        pub fn map_owned(&self, pages: crate::frame_owner::Pages<'static>,
            layout: crate::arch::memory::owned::Layout,
        ) -> Result<crate::arch::memory::owned::OwnedMapping> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) {
                return Err(HostError::Denied);
            }
            let page_count=pages.range().page_count();
            let map_start=self.counter.as_ref().and_then(|clock| clock.now_ns().ok());
            let result=self.active.map(pages, layout);
            if let (Some(before),Some(after))=(map_start,self.counter.as_ref().and_then(|clock| clock.now_ns().ok())) {
                crate::browser_guest::mapping_time(after.saturating_sub(before));
            }
            crate::browser_guest::mapping_metric(page_count,if result.is_ok(){"map"}else{"failed"});
            result.map_err(|error| {
                let (used, cap) = self.active.table_pages();
                crate::boot_journal::record_reason(format_args!("owned-map error={error:?} tables={used}/{cap}"));
                crate::browser_guest::native_failure(format_args!("owned-map error={error:?} tables={used}/{cap}"));
                if is_recoverable_mapping_oom(&error) {
                    HostError::NoMemory
                } else {
                    self.admission.poison();
                    HostError::Denied
                }
            })
        }
        pub fn protect_owned(&self, owner: &mut crate::arch::memory::owned::OwnedMapping,
            access: crate::arch::memory::owned::Access,
        ) -> Result<()> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) {
                return Err(HostError::Denied);
            }
            let result=self.active.protect(owner, access);
            result.map_err(|error| {
                self.admission.poison();
                crate::browser_guest::native_failure(format_args!("owned-protect error={error:?}"));
                HostError::Denied
            })
        }
        pub fn unmap_owned(&self, owner: crate::arch::memory::owned::OwnedMapping,
        ) -> Result<crate::frame_owner::Pages<'static>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_mapping_allowed(cpu) {
                return Err(HostError::Denied);
            }
            let page_count=owner.bytes()/4096;
            let result=self.active.unmap(owner);
            if result.is_ok(){crate::browser_guest::mapping_metric(page_count,"unmap");}
            result.map_err(|error| {
                self.admission.poison();
                crate::browser_guest::native_failure(format_args!("owned-unmap error={error:?}"));
                HostError::Denied
            })
        }
        /// Shared snapshot; no allocation and no borrowed metadata escapes.
        pub fn allocation_failure(&self) -> Option<AllocationFailure> {
            self.heap.failure()
        }

        #[track_caller]
        fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            // A preemption tail itself uses Host state to switch the scheduler
            // deadline. Never let it interrupt a live mutable State borrow.
            // Mask tokens that escape a transaction are acquired/restored by
            // their callers, outside this temporary raw interrupt mask.
            assert!(bootstrap_state_allowed(crate::arch::runtime::current_cpu_index()),
                "bootstrap Host state requires its owning CPU");
            crate::arch::runtime::with_local_interrupts_masked(|| {
            let admission = self.admission.enter()
                .expect("reentrant/concurrent bootstrap Host state");
            struct Transaction<'a> {
                state: &'a mut State,
                admission: HostAdmissionGuard<'a>,
            }
            impl Drop for Transaction<'_> {
                fn drop(&mut self) {
                    // Publish before releasing admission, including unwinding.
                    // Never clear a prior poison. Counter reads never borrow State.
                    if self.state.poisoned { self.admission.poison(); }
                    self.admission.publish_foreground(foreground_state_allowed(
                        self.state.poisoned, self.state.irq_depth, self.state.work_depth,
                    ));
                }
            }
            let transaction = Transaction {
                state: unsafe { &mut *self.state.get() }, admission,
            };
            require_healthy_host(transaction.state.poisoned || self.admission.poisoned.load(Ordering::Acquire));
            f(transaction.state)
            })
        }
        /// Parent's sole foreground poll point, including while idle. Only actual
        /// counter-delivered SCI is dispatched; no polling a fabricated IRQ.
        pub fn dispatch(&self) -> Result<()> {
            self.with(|s| {
                if s.irq_depth != 0 || crate::arch::runtime::host_mask_depth() != 0 {
                    Err(HostError::Denied)
                } else {
                    Ok(())
                }
            })?;
            self.drain_irq()?;
            loop {
                let work = self.with(|s| {
                    let w = s.work.dequeue();
                    if w.is_some() {
                        s.work_depth += 1;
                    }
                    w
                });
                let Some(work) = work else {
                    return Ok(());
                };
                unsafe {
                    work.run();
                } // no State borrow; callback may self-free/requeue
                self.with(|s| s.work_depth -= 1);
                self.drain_irq()?;
            }
        }

        pub(crate) fn primary_idle_events(&self) -> PrimaryIdleEvents {
            self.with(|s| PrimaryIdleEvents { registration:s.irq_id,
                sci:s.irq.as_ref().map(|i|s.runtime.count(&i.binding)), timer:s.runtime.timer_count() })
        }
        /// Foreign owner path: immutable clock capability and atomic metadata
        /// only. In particular, never call Host::now_ns's mutable-State fallback.

        pub(crate) fn note_primary_idle_activity(&self) {
            let Some(cpu)=crate::arch::runtime::current_cpu_index() else {self.activity.disable();return;};
            if cpu!=0 || !self.admission.shared_read_allowed(cpu) {self.activity.disable();return;}
            let Some(counter)=&self.counter else {self.activity.disable();return;};
            match counter.now_ns() {
                Ok(now)=>{self.activity.publish(now);},
                Err(_)=>self.activity.disable(),
            }
        }
        /// Mutable grace belongs solely to the admitted foreground dispatcher.
        /// The returned value is scalar freshness/veto metadata, not a lease.

        pub(crate) fn primary_idle_activity_admission(&self)->Result<primary_idle_activity::Admission> {
            if !self.foreground_available() {return Err(HostError::Denied);}
            self.with(|s| {
                if !primary_idle_activity::foreground_admitted(s.poisoned,s.irq_depth,s.work_depth,s.idle_timer.active()) {
                    return Err(HostError::Denied);
                }
                let now=s.runtime.now_ns().map_err(runtime_error)?;
                Ok(self.activity.admit(&mut s.idle_activity,now))
            })
        }

        pub(crate) fn primary_idle_activity_unchanged(&self,admission:primary_idle_activity::Admission)->bool {
            self.foreground_available() && self.activity.unchanged(admission)
        }

        pub(crate) fn primary_idle_unchanged(&self, original:PrimaryIdleEvents) -> bool {
            self.with(|s| {
                let current=PrimaryIdleEvents {registration:s.irq_id,
                    sci:s.irq.as_ref().map(|i|s.runtime.count(&i.binding)),timer:s.runtime.timer_count()};
                original.unchanged(current,s.work.pending(),s.irq_depth,s.work_depth,
                    s.irq.as_ref().is_none_or(|i|!i.running && i.seen==s.runtime.count(&i.binding)))
            })
        }

        pub(crate) fn primary_idle_mask(&self) -> Result<crate::arch::runtime::PrimaryIdleMask> {
            if !self.foreground_available() { return Err(HostError::Denied); }
            self.with(|s| {
                if s.irq_depth!=0 || s.work_depth!=0 || s.idle_timer.active() {return Err(HostError::Denied);}
                s.runtime.primary_idle_boundary().map_err(runtime_error)
            })?.mask().map_err(runtime_error)
        }

        pub(crate) fn arm_primary_idle(&self,deadline:u64) -> Result<(PrimaryIdleLease,crate::arch::runtime::PrimaryIdlePermit)> {
            self.with(|s| {
                if crate::arch::runtime::host_mask_depth()!=1 || s.idle_timer.active()
                    || s.irq_depth!=0 || s.work_depth!=0 {return Err(HostError::Denied);}
                let lease=s.idle_timer.begin()?;
                match s.runtime.arm_primary_idle(deadline) {
                    Ok(permit)=>Ok((lease,permit)),
                    Err(error)=>{s.poisoned=true;Err(runtime_error(error))},
                }
            })
        }

        pub(crate) fn finish_primary_idle(&self,lease:PrimaryIdleLease) -> Result<()> {
            // No mutable Host/Runtime reference spans either mask transition.
            if crate::arch::runtime::host_mask_depth()!=0 || !self.foreground_available() {return Err(HostError::Denied);}
            let mask=disable_mask();
            let result=self.with(|s| {
                if !s.idle_timer.matches(&lease) || s.irq_depth!=0 || s.work_depth!=0 {return Err(HostError::Denied);}
                if let Err(error)=s.runtime.cancel_timer() {s.poisoned=true;return Err(runtime_error(error));}
                s.idle_timer.finish(lease)
            });
            if result.is_err() {crate::arch::halt();}
            restore_mask(mask)?;
            result
        }
        fn drain_irq(&self) -> Result<()> {
            let mask=disable_mask();
            let pending = self.with(|s| -> Result<_> {
                if s.irq_depth != 0 {
                    return Ok(None);
                }
                let Some(irq) = s.irq.as_mut() else {
                    return Ok(None);
                };
                let Some(handler) = irq.callback else {
                    return Ok(None);
                };
                let count = s.runtime.count(&irq.binding);
                if count == irq.seen {
                    return Ok(None);
                }
                s.runtime.mask(&irq.binding).expect("SCI mask failed");
                irq.seen = s.runtime.count(&irq.binding);
                irq.running = true;
                s.irq_depth = 1;
                Ok(Some((handler, crate::arch::runtime::host_mask_depth())))
            });
            let (handler,mask_depth)=match pending {
                Ok(Some(pending))=>pending,
                Ok(None)=>{restore_mask(mask)?;return Ok(());},
                Err(error)=>{restore_mask(mask)?;return Err(error);},
            };
            let handled = unsafe { handler.invoke() }; // atomic/masked foreground IRQ context
            self.with(|s| {
                assert_eq!(crate::arch::runtime::host_mask_depth(), mask_depth, "IRQ callback leaked mask tokens");
                let irq = s.irq.as_mut().expect("lost SCI registration");
                irq.running = false;
                s.irq_depth = 0;
                // An unhandled level source stays masked and is an honest failure.
                if handled && irq.callback.is_some() {
                    s.runtime.unmask(&irq.binding).expect("SCI unmask failed");
                }
            });
            restore_mask(mask)?;
            if handled {
                Ok(())
            } else {
                Err(HostError::Internal)
            }
        }
        /// # Safety
        /// Parent has retained every installed source/stack and no other owner
        /// changes interrupt delivery. Never invoke from a callback/critical section.
        pub unsafe fn enable_interrupts(&self) -> Result<()> {
            let runtime=self.with(|s| {
                if crate::arch::runtime::host_mask_depth() != 0 || s.irq_depth != 0 || s.work_depth != 0 {
                    return Err(HostError::Denied);
                }
                Ok(s.runtime as *const Runtime)
            })?;
            // SAFETY: permanent primary Runtime, validated above on its owning
            // CPU; the State borrow has ended before interrupts can resume.
            unsafe {(&*runtime).enable_interrupts()}.map_err(runtime_error)
        }
        pub(crate) fn arm_idle_deadline(&self,deadline:u64)->Result<()> {
            self.with(|s|s.runtime.arm_timer(deadline).map_err(runtime_error))
        }
        pub(crate) fn scheduler_deadline(&self,deadline:Option<u64>)->Result<()> {
            if crate::arch::runtime::current_cpu_index().is_some_and(|cpu|cpu!=0) {
                return crate::arch::smp::scheduler_deadline(deadline).map_err(|_|HostError::Denied);
            }
            self.with(|s| {

                if s.idle_timer.active() {return Err(HostError::Denied);}
                match deadline {Some(ns)=>s.runtime.arm_timer(ns),None=>s.runtime.cancel_timer()}.map_err(runtime_error)
            })
        }
        pub(crate) fn cancel_idle_deadline(&self)->Result<()> {
            self.with(|s|s.runtime.cancel_timer().map_err(runtime_error))
        }
        /// Read the VT-d discovery registers through the unit's retained MMIO lease.
        pub(crate) fn remapper_capabilities(&self, unit: aluminos_acpi::dma::RemappingUnit)
            -> Result<(u32, u64, u64, u32)> {
            let span = Span::new(unit.register_base, unit.register_bytes)?;
            self.with(|s| {
                let lease = if let Some((_, lease, _)) = s.remappers.iter().find(|(r, _, _)| *r == span) {
                    *lease
                } else {
                    if s.claimed(span) || s.maps.iter().flatten().any(|m| m.physical.overlaps(span))
                        || s.config.mmio.iter().chain(s.ecam.iter().flatten()).any(|r| r.overlaps(span)) {
                        return Err(HostError::Denied);
                    }
                    let lease = s.map_with_window(&self.active, span.start, 4096, Some(span))?;
                    s.remappers.push((span, lease, None));
                    lease
                };
                let base = s.leases.get(lease)?.pointer;
                // VT-d VER, CAP, ECAP and GSTS are naturally aligned read-only
                // registers in the first page of every remapping unit.
                unsafe {
                    Ok(((base as *const u32).read_volatile(),
                        ((base + 8) as *const u64).read_volatile(),
                        ((base + 16) as *const u64).read_volatile(),
                        ((base + 28) as *const u32).read_volatile()))
                }
            })
        }
        /// Publish a fresh legacy translation root. Keep its tables and buffer
        /// pinned after the first register write, even on a completion timeout.
        pub(crate) fn activate_remapper(&self, unit: aluminos_acpi::dma::RemappingUnit,
            translation: crate::vtd::Translation) -> Result<core::mem::ManuallyDrop<crate::frame_owner::Pages<'static>>> {
            let span = Span::new(unit.register_base, unit.register_bytes)?;
            self.with(|s| {
                let (_, lease, active) = s.remappers.iter_mut().find(|(r, _, _)| *r == span).ok_or(HostError::Denied)?;
                let base = s.leases.get(*lease)?.pointer;
                // SAFETY: this host holds the firmware unit's exclusive register
                // lease. Register offsets and widths are for legacy VT-d.
                unsafe {
                    let gsts = (base + 0x1c) as *const u32;
                    let requester = translation.requester;
                    let slot = usize::from(requester.device()<<3 | requester.function());
                    let cap = ((base + 8) as *const u64).read_volatile();
                    if slot + 1 >= (1usize << (4 + 2*(cap as usize & 7))) { return Err(HostError::Unsupported); }
                    let established = *active;
                    match established {
                        Some((bus, context, root)) if bus == requester.bus
                            && gsts.read_volatile() == (3 << 30)
                            && ((base + 0x20) as *const u64).read_volatile() == root
                            && ((context + slot*16) as *const u64).read_volatile() == 0 => {}
                        None if gsts.read_volatile() == 0 => {}
                        _ => return Err(HostError::Denied),
                    }
                    let ecap = ((base + 0x10) as *const u64).read_volatile();
                    let version = (base as *const u32).read_volatile();
                    let iotlb = crate::vtd::legacy_iotlb(version, ecap).ok_or(HostError::Unsupported)?;
                    let root = translation.root_address();
                    let (tables, buffer) = translation.into_parts();
                    let new_context = tables.address() + 4096;
                    core::mem::forget(tables);
                    let buffer = core::mem::ManuallyDrop::new(buffer);
                    let command = (base + 0x18) as *mut u32;
                    if let Some((_, context, _)) = established {
                        // Hardware may read the context at any time. Set present last.
                        let src = (new_context + slot*16) as *const u64;
                        let dst = (context + slot*16) as *mut u64;
                        dst.add(1).write_volatile(src.add(1).read_volatile());
                        crate::arch::dma::publish();
                        dst.write_volatile(src.read_volatile());
                        crate::arch::dma::clean_context_entry(dst);
                        crate::arch::dma::publish();
                    } else {
                        ((base + 0x20) as *mut u64).write_volatile(root);
                        command.write_volatile(1 << 30);
                        crate::vtd::wait_for(|| gsts.read_volatile() & (1 << 30) != 0)?;
                    }
                    let context = (base + 0x28) as *mut u64;
                    context.write_volatile((1 << 63) | (1 << 61));
                    crate::vtd::wait_for(|| context.read_volatile() & (1 << 63) == 0)?;
                    if (context.read_volatile() >> 59) & 3 != 1 { return Err(HostError::Mapping); }
                    let invalidate = (base + iotlb) as *mut u64;
                    let cap = ((base + 8) as *const u64).read_volatile();
                    let drains = ((cap >> 54) & 1) << 48 | ((cap >> 55) & 1) << 49;
                    invalidate.write_volatile((1 << 63) | (1 << 60) | drains);
                    crate::vtd::wait_for(|| invalidate.read_volatile() & (1 << 63) == 0)?;
                    if (invalidate.read_volatile() >> 57) & 3 != 1 { return Err(HostError::Mapping); }
                    if established.is_none() {
                        command.write_volatile(1 << 31);
                        crate::vtd::wait_for(|| gsts.read_volatile() & (1 << 31) != 0)?;
                        *active = Some((requester.bus, new_context, root));
                    }
                    Ok(buffer)
                }
            })
        }
        fn delay(&self, ns: u64, progress: bool) {
            let start = self.now_ns();
            loop {
                if self.now_ns().checked_sub(start).expect("clock regressed") >= ns {
                    break;
                }
                if progress {
                    self.dispatch().expect("ACPI delay dispatch failed");
                }
                core::hint::spin_loop();
            }
        }
    }
    impl State {
        fn exclusions(&self) -> impl Iterator<Item = Span> + '_ {
            let image = Span::new(
                self.config.image.physical,
                self.config.image.virtual_end - self.config.image.virtual_start,
            )
            .expect("validated image");
            core::iter::once(image)
                .chain(self.retained.iter().flatten().copied())
                .chain(self.config.excluded_devices.iter().copied())
                .chain(self.config.boot_framebuffer.into_iter())
                .chain(
                    self.config
                        .entries
                        .iter()
                        .filter(|e| e.type_ != limine::memmap::MEMMAP_RESERVED)
                        .map(|e| Span::new(e.base, e.length).expect("validated boot entry")),
                )
        }
        /// Exclusions for a physical GPU's own non-BAR0 VRAM/framebuffer
        /// aperture after `boot_console::release_screen()`. Still excludes
        /// kernel image, retained RAM/MMIO, LAPIC/IOAPIC/SPCR, and every
        /// non-framebuffer memory map entry.
        fn exclusions_allowing_framebuffer(&self) -> impl Iterator<Item = Span> + '_ {
            let image = Span::new(
                self.config.image.physical,
                self.config.image.virtual_end - self.config.image.virtual_start,
            )
            .expect("validated image");
            core::iter::once(image)
                .chain(self.retained.iter().flatten().copied())
                .chain(self.config.excluded_devices.iter().copied())
                .chain(
                    self.config
                        .entries
                        .iter()
                        .filter(|e| {
                            !matches!(
                                e.type_,
                                limine::memmap::MEMMAP_RESERVED
                                    | limine::memmap::MEMMAP_FRAMEBUFFER
                            )
                        })
                        .map(|e| Span::new(e.base, e.length).expect("validated boot entry")),
                )
        }
        fn map(&mut self, active: &crate::arch::memory::host::HostMappings, physical: u64, bytes: usize) -> Result<NonZeroUsize> {
            self.map_with_window(active, physical, bytes, None)
        }
        fn map_with_window(&mut self, active: &crate::arch::memory::host::HostMappings, physical: u64, bytes: usize, window: Option<Span>) -> Result<NonZeroUsize> {
            self.map_with_kind(active,physical,bytes,window,MemoryKind::Device)
        }
        fn map_with_kind(&mut self, active: &crate::arch::memory::host::HostMappings, physical: u64, bytes: usize, window: Option<Span>, kind:MemoryKind) -> Result<NonZeroUsize> {
            self.leases.available()?;
            let requested = Span::new(physical, bytes as u64)?;
            let pages = authorize_pages(
                requested,
                self.config
                    .mmio
                    .iter()
                    .chain(self.ecam.iter().flatten())
                    .copied().chain(window),
                self.exclusions(),
            )?;
            self.map_authorized_pages(active, physical, requested, pages, kind)
        }
        fn map_acpi_nvs(&mut self, active: &crate::arch::memory::host::HostMappings, physical: u64, bytes: usize) -> Result<NonZeroUsize> {
            self.leases.available()?;
            let requested = Span::new(physical, bytes as u64)?;
            let pages = requested.pages()?;
            let in_nvs = self.config.entries.iter().any(|e| {
                e.type_ == limine::memmap::MEMMAP_ACPI_NVS
                    && Span::new(e.base, e.length).is_ok_and(|r| r.contains(pages))
            });
            if !in_nvs {
                return Err(HostError::Denied);
            }
            let image = Span::new(
                self.config.image.physical,
                self.config.image.virtual_end - self.config.image.virtual_start,
            )?;
            let excluded = image.overlaps(pages)
                || self.config.excluded_devices.iter().any(|e| e.overlaps(pages))
                || self.config.boot_framebuffer.is_some_and(|e| e.overlaps(pages))
                || self.ecam.iter().flatten().any(|e| e.overlaps(pages))
                || self.config.shared_firmware.as_ref().is_some_and(|owner| {
                    let p = owner.pages();
                    Span::new(p.facs_physical(), p.facs_byte_length() as u64)
                        .and_then(|s| s.pages())
                        .is_ok_and(|s| s.overlaps(pages))
                })
                || self.config.entries.iter().any(|e| {
                    e.type_ != limine::memmap::MEMMAP_ACPI_NVS
                        && Span::new(e.base, e.length).is_ok_and(|r| r.overlaps(pages))
                });
            if excluded {
                return Err(HostError::Denied);
            }
            self.map_authorized_pages(active, physical, requested, pages, MemoryKind::Normal)
        }
        fn map_authorized_pages(&mut self, active: &crate::arch::memory::host::HostMappings, physical: u64, requested: Span, pages: Span, kind: MemoryKind) -> Result<NonZeroUsize> {
            let existing = self
                .maps
                .iter()
                .flatten()
                .find(|m| m.physical.contains(pages))
                .copied();
            // A reset may have mapped only the mandatory first register page
            // before BAR sizing. Grow that last mapping in place; no alias or
            // guessed BAR extent is introduced, and authorization above covers
            // the complete newly sized resource.
            if existing.is_none() {
                let overlaps: alloc::vec::Vec<_>=self.maps.iter().enumerate().filter_map(|(i,m)|
                    m.filter(|m|m.physical.overlaps(pages)).map(|m|(i,m))).collect();
                if let [(slot,m)]=overlaps.as_slice() {
                    if m.kind!=kind {return Err(HostError::Denied);}
                    let (physical,va)=mapping_extension(m.physical,pages,m.virtual_start,self.next_va)?;
                    if va.end>self.config.aperture.end().get() {return Err(HostError::NoMemory);}
                    let mapping=Mapping::new(VirtRange::new(VirtAddr::new(va.start),va.bytes()).map_err(|_|HostError::Invalid)?,
                        PhysRange::new(PhysAddr::new(physical.start),physical.bytes()).map_err(|_|HostError::Invalid)?,
                        Permissions::ReadWrite,kind).map_err(|_|HostError::Invalid)?;
                    if let Err(error) = unsafe {active.extend(mapping)} {
                        if is_recoverable_mapping_oom(&error) {return Err(HostError::NoMemory);}
                        self.poisoned=true;return Err(HostError::Mapping);
                    }
                    self.maps[*slot]=Some(CachedMap{physical:pages,virtual_start:m.virtual_start,kind});
                    self.next_va=va.end;
                }
            }
            let existing=existing.or_else(||self.maps.iter().flatten().find(|m|m.physical.contains(pages)).copied());
            let map = if let Some(m) = existing {
                if m.kind!=kind {return Err(HostError::Denied);}
                m
            } else {
                if self
                    .maps
                    .iter()
                    .flatten()
                    .any(|m| m.physical.overlaps(pages))
                {
                    return Err(HostError::Denied);
                }
                let va = Span::new(self.next_va, pages.bytes())?;
                let slot=reserve_mapping_slot(&mut self.maps,va,self.config.aperture.end().get())?;
                let mut offset=0;
                while offset<pages.bytes() {
                let bytes=if kind==MemoryKind::DeviceWriteCombining {
                    (pages.bytes()-offset).min((crate::boot_store::EXTENSION_WRITES-4) as u64*4096)
                } else {pages.bytes()};
                let mapping = Mapping::new(
                    VirtRange::new(VirtAddr::new(va.start+offset), bytes)
                        .map_err(|_| HostError::Invalid)?,
                    PhysRange::new(PhysAddr::new(pages.start+offset), bytes)
                        .map_err(|_| HostError::Invalid)?,
                    Permissions::ReadWrite,
                    kind,
                )
                .map_err(|_| HostError::Invalid)?;
                let result=unsafe { active.extend(mapping) };
                if let Err(error) = result {
                    if offset == 0 && is_recoverable_mapping_oom(&error) {
                        return Err(HostError::NoMemory);
                    }
                    self.poisoned = true;
                    return Err(HostError::Mapping);
                }
                offset+=bytes;
                }
                let m = CachedMap {
                    physical: pages,
                    virtual_start: va.start,
                    kind,
                };
                self.maps[slot] = Some(m);
                self.next_va = va.end;
                m
            };
            let pointer = usize::try_from(
                map.virtual_start
                    .checked_add(physical - map.physical.start)
                    .ok_or(HostError::Mapping)?,
            )
            .map_err(|_| HostError::Mapping)?;
            self.leases.insert(Lease {
                pointer,
                physical: requested,
            })
        }
        fn authorize(&self, pointer: usize, bytes: usize, write: bool) -> Result<()> {
            let span = Span::new(pointer as u64, bytes as u64)?;
            if pointer % bytes != 0 {
                return Err(HostError::Invalid);
            }
            if self.leases.iter().any(|(_, l)| {
                Span::new(l.pointer as u64, l.physical.bytes()).is_ok_and(|r| r.contains(span))
                    && Span::new(l.physical.start + (pointer - l.pointer) as u64, bytes as u64)
                        .is_ok_and(|physical| !self.claimed(physical))
            }) {
                return Ok(());
            }
            if write
                && self.config.shared_firmware.as_ref().is_some_and(|owner| {
                    let p = owner.pages();
                    p.facs_physical()
                        .checked_add(p.hhdm_offset())
                        .and_then(|start| Span::new(start, p.facs_byte_length() as u64).ok())
                        .is_some_and(|r| r.contains(span))
                })
            {
                return Ok(());
            }
            if !write
                && self.retained.iter().flatten().any(|r| {
                    r.start
                        .checked_add(self.hhdm)
                        .and_then(|start| Span::new(start, r.bytes()).ok())
                        .is_some_and(|r| r.contains(span))
                })
            {
                return Ok(());
            }
            Err(HostError::Denied)
        }
    }
    // No additional page-table owner or raw mapping API: every access uses the
    // original Host admission, mapping cache, retained leases and ISA barriers.
    struct NativeConfig(usize, Option<u32>);
    impl crate::pci_device::Configuration for NativeConfig {
        fn owner(&self) -> Option<u32> {
            self.1
        }
        fn read8(&mut self, offset: usize) -> Result<u8> {
            crate::pci_device::bounds(4096, offset, 1)?;
            // SAFETY: NativeConfig is issued only for the retained exclusive
            // ECAM lease under Host admission; bounds above cover this byte.
            Ok(unsafe { read((self.0 + offset) as *mut u8, MemoryWidth::U8) } as u8)
        }
        fn write8(&mut self, offset: usize, value: u8) -> Result<()> {
            crate::pci_device::bounds(4096, offset, 1)?;
            // SAFETY: same retained exclusive ECAM lease and checked byte; the
            // handoff driver limits writes to authenticated PCI_CFG registers.
            unsafe { write((self.0 + offset) as *mut u8, MemoryWidth::U8, value as u64); }
            Ok(())
        }
        fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
            let w = if short {
                MemoryWidth::U16
            } else {
                MemoryWidth::U32
            };
            crate::pci_device::bounds(4096, offset, width(w))?;
            Ok(unsafe { read((self.0 + offset) as *mut u8, w) } as u32)
        }
        fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
            let w = if short {
                MemoryWidth::U16
            } else {
                MemoryWidth::U32
            };
            crate::pci_device::bounds(4096, offset, width(w))?;
            unsafe {
                write((self.0 + offset) as *mut u8, w, value as u64);
            }
            Ok(())
        }
    }
    fn dma_off(c: &mut NativeConfig) -> Result<()> {
        use crate::pci_device::Configuration;
        if c.read(4, true)? & 4 != 0 {
            return Err(HostError::Denied);
        }
        translation_off(c)
    }
    fn translation_off(c: &mut NativeConfig) -> Result<()> {
        crate::pci_device::translation_off(c)
    }
    impl State {
        fn claimed(&self, span: Span) -> bool {
            self.claimed_except(span, None)
        }
        fn claimed_except(&self, span: Span, except: Option<NonZeroUsize>) -> bool {
            if self.its_claim.is_some_and(|r|r.overlaps(span)) { return true; }
            if self.remappers.iter().any(|(r, _, _)| r.overlaps(span)) { return true; }
            self.devices
                .iter()
                .any(|(id, d)| Some(id) != except && d.conflicts(span))
        }
        /// PCI handles are mediated on every read/write and become inaccessible
        /// once the function is claimed. An outstanding raw map cannot be revoked.
        fn configuration_conflict(&self, span: Span) -> Option<crate::pci_device::ClaimStage> {
            let conflict = |owner: Span, device| crate::pci_device::ClaimStage::ConfigConflict {
                start: span.start, owner_start: owner.start, owner_end: owner.end, device,
            };
            if self.claimed(span) { return Some(conflict(span, true)); }
            self.leases.iter().find(|(id, lease)| lease.physical.overlaps(span)
                && !self.pci.iter().any(|(_, handle)| handle == id))
                .map(|(_, lease)| conflict(lease.physical, false))
        }
        fn pci_exclusions(&self, except: Option<NonZeroUsize>) -> alloc::vec::Vec<crate::derpl_bridge::pci_bus::PciSpan> {
            let mut spans = alloc::vec::Vec::new();
            let push = |out: &mut alloc::vec::Vec<_>, span: Span, device: bool| {
                out.push(crate::derpl_bridge::pci_bus::PciSpan { start: span.start, end: span.end, device });
            };
            if let Some(span) = self.its_claim { push(&mut spans, span, true); }
            for &(span, _, _) in &self.remappers { push(&mut spans, span, true); }
            for (id, lease) in self.leases.iter() {
                if Some(id) != except && !self.pci.iter().any(|(_, handle)| *handle == id) {
                    push(&mut spans, lease.physical, false);
                }
            }
            spans
        }
        fn device_config(&self, id: NonZeroUsize) -> Result<NativeConfig> {
            let d = self.devices.get(id)?;
            if !d.healthy || d.runtime_transferred {
                return Err(HostError::Denied);
            }
            let owner = self.pci_owners.get(id.get() - 1).copied().flatten();
            Ok(NativeConfig(self.leases.get(d.lease)?.pointer, owner))
        }
    }
    /// Immutable snapshot of authentic retained mappings. It cannot be built from
    /// addresses by a caller. Only fixed-home checked scalar MMIO is exposed.
    /// Internal Backend use only: &self/Arc do not grant concurrent driver or
    /// callback/IRQ reentry. FixedNet serializes its whole operation by exclusive
    /// ownership on its cooperative home, with local interrupts masked.
    pub(crate) struct RuntimeDevice {
        host: &'static BootstrapHost,
        id: NonZeroUsize,
        bars: [Option<(usize, u64)>; 6],
        borrowed: u8,
        home: RuntimeHome,
    }
    impl RuntimeDevice {
        pub(crate) fn boot(&self) -> bool { self.home.boot() }
        pub(crate) fn check(&self) -> Result<()> {
            if self.home.allowed(crate::arch::runtime::current_cpu_index())
                && !self.host.admission.poisoned.load(Ordering::Acquire) {
                Ok(())
            } else { Err(HostError::Denied) }
        }
        pub(crate) fn quarantine(&self) { self.home.quarantine(); }
        pub(crate) fn transfer(&self, home: usize) -> Result<()> {
            let cpus = crate::arch::runtime::cpu_count();
            if home >= cpus { return Err(HostError::Denied); }
            if crate::arch::runtime::current_cpu_index() != Some(0) || !self.boot() {
                return Err(HostError::Denied);
            }
            self.host.with(|s| {
                use crate::pci_device::Configuration;
                let mut config = s.device_config(self.id)?;
                // Initialization completed, memory decode + bus mastering live,
                // I/O decode absent. No PCI mutation is allowed after revocation.
                if config.read(4, true)? & 7 != 6 { return Err(HostError::Denied); }
                let d = s.devices.get_mut(self.id)?;
                if d.borrowed_bars != self.borrowed { return Err(HostError::Denied); }
                d.runtime_transferred = true;
                // All later paths retain backing, including a poisoned publish.
                self.home.publish(home, cpus)
            })
        }
        pub(crate) fn access(&self, bar: u8, offset: u64, w: MemoryWidth,
            value: Option<u64>) -> Result<u64> {
            self.check()?;
            let (base, bytes) = self.bars.get(usize::from(bar)).and_then(|b| *b)
                .ok_or(HostError::Denied)?;
            let offset = usize::try_from(offset).map_err(|_| HostError::Invalid)?;
            crate::pci_device::bounds(bytes, offset, width(w))?;
            let p = base.checked_add(offset).ok_or(HostError::Invalid)?;
            if p % width(w) != 0 { return Err(HostError::Invalid); }
            // SAFETY: admitted lease is permanently retained. Exclusive Driver
            // checks fixed CPU before queue access; this second check protects
            // MMIO. Revocation freezes config/decode and all borrowed BARs.
            // No references escape, and quarantine never reclaims live backing.
            match value {
                Some(v) => { unsafe { write(p as *mut u8, w, v) }; Ok(0) }
                None => Ok(unsafe { read(p as *mut u8, w) }),
            }
        }
    }
    impl BootstrapHost {
        pub(crate) fn device_runtime(&'static self, token: &FunctionToken)
            -> Result<alloc::sync::Arc<RuntimeDevice>> {
            if crate::arch::runtime::current_cpu_index() != Some(0) {
                return Err(HostError::Denied);
            }
            self.with(|s| {
                s.device_config(token.0)?;
                let d = s.devices.get(token.0)?;
                if d.borrowed_bars == 0 { return Err(HostError::Denied); }
                let mut bars = [None; 6];
                for (i, bar) in d.bars.iter().enumerate() {
                    if let Some(bar) = bar {
                        if d.borrowed_bars & (1 << i) == 0 { return Err(HostError::Denied); }
                        let lease = s.leases.get(bar.lease.ok_or(HostError::Denied)?)?;
                        if lease.physical != bar.physical { return Err(HostError::Denied); }
                        bars[i] = Some((lease.pointer, bar.physical.bytes()));
                    }
                }
                Ok(alloc::sync::Arc::new(RuntimeDevice {
                    host: self, id: token.0, bars, borrowed: d.borrowed_bars,
                    home: RuntimeHome::new(),
                }))
            })
        }
    }
    impl BootstrapHost {
        pub(crate) fn claim_function(
            &self,
            root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function,
            handoff: Option<crate::input_handoff::FirmwareHandoff<'_>>,
            stage: &mut crate::pci_device::ClaimStage,
        ) -> Result<FunctionToken> {
            let reset = aluminos_iwlwifi::supports(f.class, f.subclass, f.vendor_id, f.device_id, f.subsystem)
                .then_some(crate::pci_device::ProtocolReset::PcieFlr);
            self.claim_function_inner(root, f, handoff, None, None, reset, &[], stage)
        }

        pub(crate) fn claim_nvidia_function(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, parent: &aluminos_pci::Function,
            _proof: &crate::boot_launch::VerifiedNvidiaHandoff,
            stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            if f.vendor_id != 0x10de || f.device_id != 0x2531 || f.address.segment != 0
                || f.address.bus != 1 || f.address.device() != 0 || f.address.function() != 0
                || root.segment() != 0 || root.base_bus() != 0
                || parent.address.segment != 0 || parent.address.bus != 0
                || parent.address.device() != 2 || parent.address.function() != 0
                || parent.header_type != 1 || parent.class != 6 || parent.subclass != 4
                || parent.bridge.is_none_or(|b| b.primary != 0 || b.secondary != 1 || b.subordinate != 1) {
                return Err(HostError::Denied);
            }
            self.claim_function_inner(root, f, None, Some(parent), None, None, &[], stage)
        }

        pub(crate) fn claim_nvidia_audio(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, parent: &aluminos_pci::Function,
            gpu: &FunctionToken, stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            if f.vendor_id != 0x10de || f.device_id != 0x228e || f.class != 4 || f.subclass != 3
                || f.address.segment != 0 || f.address.bus != 1 || f.address.device() != 0
                || f.address.function() != 1 || root.segment() != 0 || root.base_bus() != 0
                || parent.address.segment != 0 || parent.address.bus != 0
                || parent.address.device() != 2 || parent.address.function() != 0
                || parent.header_type != 1 || parent.class != 6 || parent.subclass != 4
                || parent.bridge.is_none_or(|b| b.primary != 0 || b.secondary != 1 || b.subordinate != 1) {
                return Err(HostError::Denied);
            }
            self.claim_function_inner(root, f, None, Some(parent), Some(gpu), None, &[], stage)
        }
        pub(crate) fn claim_xhci_function(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, _proof: &crate::boot_launch::VerifiedUsbHandoff, stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            if f.class!=0x0c || f.subclass!=3 || f.programming_interface!=0x30 {
                return Err(HostError::Unsupported);
            }
            self.claim_function_inner(root,f,None,None,None,Some(crate::pci_device::ProtocolReset::Xhci),&[],stage)
        }
        pub(crate) fn claim_hda_function(&self, root:&aluminos_acpi::pci::PciRoot,
            f:&aluminos_pci::Function, stage:&mut crate::pci_device::ClaimStage)->Result<FunctionToken> {
            if (f.class,f.subclass,f.programming_interface)!=(4,3,0) || f.address.bus!=root.base_bus() {
                return Err(HostError::Unsupported);
            }
            self.claim_function_inner(root,f,None,None,None,Some(crate::pci_device::ProtocolReset::Hda),&[],stage)
        }
        pub(crate) fn claim_lpss_i2c_function(&self, root:&aluminos_acpi::pci::PciRoot,
            f:&aluminos_pci::Function, inventory:&[aluminos_pci::Function], stage:&mut crate::pci_device::ClaimStage)->Result<FunctionToken> {
            if !crate::lpss_i2c_device::is_supported_pci(f.vendor_id, f.device_id)
                || (f.class,f.subclass)!=(0x0c,0x80) || f.address.bus!=root.base_bus() {
                return Err(HostError::Unsupported);
            }
            let mut occupied_bars = alloc::vec::Vec::new();
            for other in inventory {
                if other.address.segment != root.segment() { continue; }
                let mut i = 0usize;
                while i + 1 < other.bar_count as usize && i + 1 < other.bars.len() {
                    let low = other.bars[i];
                    if low & 1 == 0 && low & 6 == 4 {
                        let base = u64::from(low & !15) | (u64::from(other.bars[i + 1]) << 32);
                        if base != 0 { occupied_bars.push(base); }
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            self.claim_function_inner(root,f,None,None,None,Some(crate::pci_device::ProtocolReset::LpssI2c),&occupied_bars,stage)
        }
        pub(crate) fn claim_nvme_function(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, parent:Option<&aluminos_pci::Function>, stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            if f.class != 1 || f.subclass != 8 || f.programming_interface != 2 {
                return Err(HostError::Unsupported);
            }
            self.claim_function_inner(root,f,None,parent,None,Some(crate::pci_device::ProtocolReset::Nvme),&[],stage)
        }
        pub(crate) fn claim_intel_gpu_function(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, _proof: &crate::boot_launch::VerifiedIntelGpu,
            stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            if !crate::intel_gpu::supported(f) || root.segment()!=0 || root.base_bus()!=0 {
                return Err(HostError::Denied);
            }
            self.claim_function_inner(root,f,None,None,None,Some(crate::pci_device::ProtocolReset::PcieFlr),&[],stage)
        }
        fn claim_function_inner(&self, root: &aluminos_acpi::pci::PciRoot,
            f: &aluminos_pci::Function, handoff: Option<crate::input_handoff::FirmwareHandoff<'_>>,
            parent: Option<&aluminos_pci::Function>, sibling: Option<&FunctionToken>, protocol_reset: Option<crate::pci_device::ProtocolReset>,
            inventory_bars: &[u64],
            stage: &mut crate::pci_device::ClaimStage) -> Result<FunctionToken> {
            self.with(|s| {
                use crate::pci_device::{ClaimStage, Configuration, size_bars, translate};
                *stage = ClaimStage::Header;
                if s.irq_depth != 0
                    || f.header_type != 0
                    || f.bridge.is_some()
                    || (parent.is_none() && f.address.bus != root.base_bus())
                    || f.bar_count != 6
                {
                    return Err(HostError::Unsupported);
                }
                // Authenticate the proof's exact inventory kind before mapping or
                // accessing PCI_CFG. Live identity is independently rechecked below.
                if let Some(proof) = handoff { proof.authenticate(f)?; }
                let mut parent_id = None;
                let mut parent_config = if let Some(parent) = parent {
                    *stage = ClaimStage::ParentBridge;
                    let bridge = parent.bridge.ok_or(HostError::Denied)?;
                    if parent.address.segment != root.segment() || f.address.segment != root.segment()
                        || parent.address.bus != root.base_bus() || !bridge.directly_connects(root.base_bus(), f.address.bus) {
                        return Err(HostError::Denied);
                    }
                    let address = PciAddress::new(parent.address.segment, parent.address.bus,
                        parent.address.device(), parent.address.function())?;
                    let physical = root.configuration_address(&s.mcfg[..s.mcfg_len], address, 0, Width::U32)
                        .map_err(|_|HostError::Denied)?;
                    let span = Span::new(physical, 4096)?;
                    if let Some(sibling) = sibling {
                        let gpu_address = PciAddress::new(f.address.segment, f.address.bus, f.address.device(), 0)?;
                        let gpu_physical = root.configuration_address(&s.mcfg[..s.mcfg_len], gpu_address, 0, Width::U32)
                            .map_err(|_|HostError::Denied)?;
                        let id = s.devices.get(sibling.0)?.retained_parent(Span::new(gpu_physical,4096)?)?;
                        let retained = s.devices.get(id)?;
                        if !retained.healthy || retained.config != span { return Err(HostError::Denied); }
                        let mut c = NativeConfig(s.leases.get(retained.lease)?.pointer, s.pci_owners.get(id.get() - 1).copied().flatten());
                        if c.read(0,false)? != (u32::from(parent.vendor_id) | u32::from(parent.device_id)<<16)
                            || c.read(0x18,false)? & 0x00ff_ffff != bridge.bus_register()
                            || c.read(0x0c,false)? >> 16 & 0x7f != 1 { return Err(HostError::Denied); }
                        parent_id = Some(id);
                        Some(c)
                    } else {
                        *stage = ClaimStage::ConfigExclusivity;
                        if let Some(conflict) = s.configuration_conflict(span) {
                            *stage = conflict;
                            return Err(HostError::Denied);
                        }
                        s.devices.available()?;
                        *stage = ClaimStage::ConfigMap;
                        let lease = s.map(&self.active, physical, 4096)?;
                        *stage = ClaimStage::Identity;
                        let mut c = NativeConfig(s.leases.get(lease)?.pointer, None);
                        if c.read(0, false)? != (u32::from(parent.vendor_id) | (u32::from(parent.device_id) << 16))
                            || c.read(4, true)? != u32::from(parent.command)
                            || c.read(0x18, false)? & 0x00ff_ffff != bridge.bus_register()
                            || c.read(0x0c, false)? >> 16 & 0x7f != 1 { return Err(HostError::Denied); }
                        let excluded = s.pci_exclusions(Some(lease));
                        let parent_owner = crate::pci_device::claim_config(parent.address, physical, &excluded, stage)?;
                        c.1 = Some(parent_owner);
                        // Retain configuration ownership so AML and future native
                        // claimants cannot reroute this endpoint after validation.
                        let pid = s.devices.insert(FunctionClaim { parent: None, config: span, lease, bars: [None;6],
                            quarantine_windows:[None;aluminos_acpi::pci::CRS_WINDOWS], healthy:true, runtime_transferred:false,
                            memory_enabled:false, borrowed_bars:0 })?;
                        if let Some(slot) = s.pci_owners.get_mut(pid.get() - 1) { *slot = Some(parent_owner); }
                        parent_id = Some(pid);
                        Some(c)
                    }
                } else { None };
                *stage = ClaimStage::RootConfig;
                let a = PciAddress::new(
                    f.address.segment,
                    f.address.bus,
                    f.address.device(),
                    f.address.function(),
                )?;
                let physical = root
                    .configuration_address(&s.mcfg[..s.mcfg_len], a, 0, Width::U32)
                    .map_err(|_| HostError::Denied)?;
                let span = Span::new(physical, 4096)?;
                s.devices.available()?;
                if let Some(conflict) = s.configuration_conflict(span) {
                    *stage = conflict;
                    return Err(HostError::Denied);
                }
                *stage = ClaimStage::ConfigMap;
                let lease = s.map(&self.active, physical, 4096)?;
                let mut c = NativeConfig(s.leases.get(lease)?.pointer, None);
                *stage = ClaimStage::Identity;
                let identity = (|| {
                    if c.read(0, false)? != (f.vendor_id as u32 | (f.device_id as u32) << 16)
                        || c.read(8, false)?
                            != (f.revision as u32
                                | (f.programming_interface as u32) << 8
                                | (f.subclass as u32) << 16
                                | (f.class as u32) << 24)
                        || ((c.read(12, false)? >> 16) & 255)
                            != (f.header_type as u32 | if f.multifunction { 128 } else { 0 })
                        || c.read(4, true)? != f.command as u32
                    {
                        return Err(HostError::Denied);
                    }
                    for (i, v) in f.bars.iter().enumerate() {
                        if c.read(16 + i * 4, false)? != *v {
                            return Err(HostError::Denied);
                        }
                    }
                    if let Some((vendor, device)) = f.subsystem {
                        if c.read(44, false)? != (vendor as u32 | (device as u32) << 16) {
                            return Err(HostError::Denied);
                        }
                    }
                    // Command was just authenticated against the inventory above.
                    *stage = if f.command & 4 != 0 {
                        ClaimStage::BusMasterEnabled
                    } else {
                        ClaimStage::DmaOff
                    };
                    if handoff.is_some() || parent.is_some() || protocol_reset.is_some() {
                        if let Some(active)=crate::pci_device::active_translation(&mut c)? {
                            *stage=ClaimStage::TranslationEnabled {offset:active.offset,capability:active.capability,control:active.control};
                            return Err(HostError::Denied);
                        }
                        Ok(())
                    } else { dma_off(&mut c) }
                })();
                if let Err(e) = identity {
                    s.leases.remove(lease)?;
                    return Err(e);
                }
                let lpss_assigned_bar0 = if protocol_reset == Some(crate::pci_device::ProtocolReset::LpssI2c)
                    && (f.bars[0] & 15 == 4)
                    && (u64::from(f.bars[0] & !15) | (u64::from(f.bars[1]) << 32)) == 0
                {
                    *stage = ClaimStage::LpssReset;
                    let windows: alloc::vec::Vec<_> = root.windows().collect();
                    let assigned = if f.command & 7 == 0 {
                        crate::pci_device::select_unassigned_mmio_bar(
                            &windows,
                            inventory_bars,
                            4096,
                            |addr, bytes| {
                                let Ok(cand) = Span::new(addr, bytes) else { return true; };
                                s.claimed(cand)
                                    || s.ecam.iter().flatten().any(|e| e.overlaps(cand))
                                    || s.exclusions().any(|e| e.overlaps(cand))
                                    || s.leases.iter().any(|(_, l)| l.physical.overlaps(cand))
                            },
                        )
                    } else {
                        None
                    };
                    let Some(assigned) = assigned else {
                        s.leases.remove(lease)?;
                        return Err(HostError::Denied);
                    };
                    Some(assigned)
                } else {
                    None
                };
                // From the first config mutation onward ownership is permanent,
                // even if sizing, restoration, authorization or mapping fails.
                *stage = ClaimStage::QuarantineWindows;
                let mut quarantine_windows = [None; aluminos_acpi::pci::CRS_WINDOWS];
                for (i, w) in root
                    .windows()
                    .filter(|w| w.kind == aluminos_acpi::pci::ResourceKind::Memory)
                    .enumerate()
                {
                    *quarantine_windows.get_mut(i).ok_or(HostError::NoMemory)? = Some(Span::new(
                        w.bus_start
                            .checked_add(w.translation)
                            .ok_or(HostError::Invalid)?,
                        w.length,
                    )?);
                }
                let excluded = s.pci_exclusions(Some(lease));
                let owner = crate::pci_device::claim_config(f.address, physical, &excluded, stage)?;
                c.1 = Some(owner);
                let id = s.devices.insert(FunctionClaim {
                    parent: parent_id,
                    config: span,
                    lease,
                    bars: [None; 6],
                    quarantine_windows,
                    healthy: false,
                    runtime_transferred: false,
                    memory_enabled: false,
                    borrowed_bars: 0,
                })?;
                if let Some(slot) = s.pci_owners.get_mut(id.get() - 1) { *slot = Some(owner); }
                // This genuine token owns an unsized, unhealthy function. No
                // public Device or BAR handle exists until the entire transaction
                // succeeds; Host admission prevents AML/interleaved config access.
                let token = FunctionToken(id);
                let mut reset_proved = handoff.is_none() && parent.is_none() && protocol_reset.is_none();
                let result = (|| {
                    if protocol_reset==Some(crate::pci_device::ProtocolReset::PcieFlr) {
                        *stage=ClaimStage::FunctionReset;
                        if let Err(error)=crate::pci_device::function_reset(&mut c,||s.runtime.now_ns().map_err(runtime_error)) {
                            *stage=ClaimStage::ResetReadback { id:c.read(0,false)?, command:c.read(4,true)? };
                            return Err(error);
                        }
                        reset_proved=true;
                        *stage=ClaimStage::ResetTranslation;
                        dma_off(&mut c)?;
                        crate::pci_device::clear_reset_interrupts(&mut c)?;
                        *stage=ClaimStage::RestoreBars;
                        crate::pci_device::restore_reset_bars(&mut c,&f.bars)?;
                    }
                    if let Some(kind @ (crate::pci_device::ProtocolReset::Xhci | crate::pci_device::ProtocolReset::Nvme | crate::pci_device::ProtocolReset::Hda | crate::pci_device::ProtocolReset::LpssI2c)) = protocol_reset {
                        // Both protocols have their reset registers in BAR0's
                        // first page. Stop firmware DMA before resource sizing;
                        // quarantine unresolved root windows on any failure.
                        *stage=match kind {crate::pci_device::ProtocolReset::Xhci=>ClaimStage::UsbWindow,
                            crate::pci_device::ProtocolReset::Nvme=>ClaimStage::NvmeWindow,
                            crate::pci_device::ProtocolReset::Hda=>ClaimStage::SoundReset,
                            crate::pci_device::ProtocolReset::LpssI2c=>ClaimStage::LpssReset,
                            crate::pci_device::ProtocolReset::PcieFlr=>return Err(HostError::Invalid)};
                        if kind == crate::pci_device::ProtocolReset::LpssI2c {
                            crate::pci_device::wake_pm_d0(&mut c, || s.runtime.now_ns().map_err(runtime_error))?;
                            if let Some(assigned) = lpss_assigned_bar0 {
                                crate::pci_device::assign_unassigned_bar0(&mut c, assigned, 4096)?;
                            }
                        }
                        let bus = if let Some(assigned) = lpss_assigned_bar0 {
                            assigned
                        } else {
                            match f.bars[0]&15 {
                                4=>u64::from(f.bars[0]&!15)|(u64::from(f.bars[1])<<32),
                                0 if matches!(kind, crate::pci_device::ProtocolReset::Hda | crate::pci_device::ProtocolReset::LpssI2c)=>u64::from(f.bars[0]),
                                _=>return Err(HostError::Denied),
                            }
                        };
                        let reset_bar=crate::pci_device::SizedBar {bus,bytes:4096};
                        if let Some(parent)=parent_config.as_mut() { crate::pci_device::bridge_covers(parent,reset_bar,false)?; }
                        let physical=Span::new(translate(reset_bar,root.windows())?,4096)?;
                        if bus==0 || physical.start%4096!=0 || s.claimed_except(physical,Some(id))
                            || s.ecam.iter().flatten().any(|e|e.overlaps(physical))
                            || s.leases.iter().any(|(_,l)|l.physical.overlaps(physical)) {return Err(HostError::Denied);}
                        let window=root.windows().find(|w|w.kind==aluminos_acpi::pci::ResourceKind::Memory
                            && w.translate(bus,4096)==Ok(physical.start)).ok_or(HostError::Denied)?;
                        let allowed=Span::new(window.bus_start.checked_add(window.translation).ok_or(HostError::Invalid)?,window.length)?;
                        let reset_lease=s.map_with_window(&self.active,physical.start,4096,Some(allowed))?;
                        let mut mmio=NativeConfig(s.leases.get(reset_lease)?.pointer, None);
                        let command=c.read(4,true)?;
                        c.write(4,true,command|2)?;
                        if c.read(4,true)?!=command|2 {return Err(HostError::Mapping);}
                        match kind {
                            crate::pci_device::ProtocolReset::Xhci=>{
                                *stage=ClaimStage::UsbReset;
                                crate::pci_device::reset_xhci(&mut mmio,f.vendor_id,||s.runtime.now_ns().map_err(runtime_error))?;
                            }
                            crate::pci_device::ProtocolReset::Hda=>{
                                crate::pci_device::reset_hda(&mut mmio,||s.runtime.now_ns().map_err(runtime_error))?;
                            }
                            crate::pci_device::ProtocolReset::LpssI2c=>{
                                crate::pci_device::reset_lpss_i2c(&mut mmio,||s.runtime.now_ns().map_err(runtime_error))?;
                            }
                            crate::pci_device::ProtocolReset::Nvme=>{
                                *stage=ClaimStage::NvmeReset;
                                crate::pci_device::reset_nvme(&mut mmio,||s.runtime.now_ns().map_err(runtime_error))?;
                            }
                            crate::pci_device::ProtocolReset::PcieFlr=>return Err(HostError::Invalid),
                        }
                        reset_proved=true;
                        crate::pci_device::clear_bus_master(&mut c)?;
                        s.leases.remove(reset_lease)?;
                        dma_off(&mut c)?;
                    }
                    if sibling.is_some() {
                        // HDA lacks FLR. Its mandatory reset register precedes
                        // resource sizing; reserve all unresolved root windows
                        // above, then map only its authenticated register page.
                        *stage = ClaimStage::SoundReset;
                        if f.bars[0]&15 != 0 || f.bars[0]==0 || c.read(4,true)?&2==0 {
                            return Err(HostError::Denied);
                        }
                        let reset_bar=crate::pci_device::SizedBar {bus:u64::from(f.bars[0]),bytes:4096};
                        crate::pci_device::bridge_covers(parent_config.as_mut().ok_or(HostError::Denied)?,reset_bar,false)?;
                        let physical=Span::new(translate(reset_bar,root.windows())?,4096)?;
                        if physical.start%4096!=0 || s.claimed_except(physical,Some(id))
                            || s.ecam.iter().flatten().any(|e|e.overlaps(physical))
                            || s.leases.iter().any(|(_,l)|l.physical.overlaps(physical)) {return Err(HostError::Denied);}
                        let window=root.windows().find(|w|w.kind==aluminos_acpi::pci::ResourceKind::Memory
                            && w.translate(reset_bar.bus,4096)==Ok(physical.start)).ok_or(HostError::Denied)?;
                        let allowed=Span::new(window.bus_start.checked_add(window.translation).ok_or(HostError::Invalid)?,window.length)?;
                        let reset_lease=s.map_with_window(&self.active,physical.start,4096,Some(allowed))?;
                        let mut mmio=NativeConfig(s.leases.get(reset_lease)?.pointer, None);
                        crate::pci_device::reset_hda(&mut mmio,||s.runtime.now_ns().map_err(runtime_error))?;
                        reset_proved=true;
                        crate::pci_device::clear_bus_master(&mut c)?;
                        crate::pci_device::idle_pcie_function(&mut c)?;
                        s.leases.remove(reset_lease)?;
                        dma_off(&mut c)?;
                    } else if parent.is_some() && protocol_reset.is_none() {
                        *stage = ClaimStage::FunctionReset;
                        crate::pci_device::function_reset(&mut c, || s.runtime.now_ns().map_err(runtime_error))?;
                        reset_proved = true;
                        dma_off(&mut c)?;
                        // FLR retains BAR assignment; never restore stale guesses.
                        for (i, bar) in f.bars.iter().enumerate() {
                            if c.read(16 + 4*i, false)? != *bar { return Err(HostError::Denied); }
                        }
                    }
                    if let Some(proof) = handoff {
                        *stage = proof.stage();
                        let receipt = crate::input_handoff::reset_claim(&mut c, f, &token, proof)?;
                        if !receipt.belongs_to(&token) { return Err(HostError::Denied); }
                        reset_proved = true;
                        *stage = ClaimStage::BusMasterClear;
                        // Recheck unchanged identity/assignment before command mutation.
                        if c.read(0, false)? != (f.vendor_id as u32 | (f.device_id as u32) << 16)
                            || c.read(4, true)? != f.command as u32 { return Err(HostError::Denied); }
                        for (i, bar) in f.bars.iter().enumerate() {
                            if c.read(16 + i * 4, false)? != *bar { return Err(HostError::Denied); }
                        }
                        crate::pci_device::clear_bus_master(&mut c)?;
                        dma_off(&mut c)?;
                    }
                    *stage = ClaimStage::BarSizing;
                    let bars = if parent.is_some() || protocol_reset.is_some() { crate::pci_device::size_memory_bars(&mut c)? } else { size_bars(&mut c)? };
                    if handoff.is_some() { crate::input_handoff::validate_sized(f, &bars)?; }
                    let mut windows = [None; 6];
                    for (i, bar) in bars.iter().enumerate() {
                        let Some(bar) = bar else { continue };
                        if let Some(parent) = parent_config.as_mut() {
                            crate::pci_device::bridge_covers(parent, *bar, f.bars[i] & 8 != 0)?;
                        }
                        *stage = ClaimStage::BarTranslation;
                        let cpu = translate(*bar, root.windows())?;
                        let physical = Span::new(cpu, bar.bytes)?;
                        let pages = physical.pages()?;
                        let window = root
                            .windows()
                            .find(|w| {
                                w.kind == aluminos_acpi::pci::ResourceKind::Memory
                                    && w.translate(bar.bus, bar.bytes) == Ok(cpu)
                            })
                            .ok_or(HostError::Denied)?;
                        let allowed = Span::new(
                            window
                                .bus_start
                                .checked_add(window.translation)
                                .ok_or(HostError::Invalid)?,
                            window.length,
                        )?;
                        *stage = ClaimStage::BarExclusions;
                        let physical_gpu = (parent.is_some() && protocol_reset.is_none())
                            || protocol_reset == Some(crate::pci_device::ProtocolReset::PcieFlr);
                        let excluded = if physical_gpu && f.class == 3 && i != 0 {
                            s.exclusions_allowing_framebuffer().any(|e| e.overlaps(pages))
                        } else {
                            s.exclusions().any(|e| e.overlaps(pages))
                        };
                        if !allowed.contains(pages)
                            || s.ecam.iter().flatten().any(|e| e.overlaps(pages))
                            || excluded
                            || s.claimed_except(physical, Some(id))
                            || s.devices
                                .get(id)?
                                .bars
                                .iter()
                                .flatten()
                                .any(|b| b.physical.overlaps(physical))
                            || s.leases.iter().any(|(_, l)| l.physical.overlaps(physical))
                        {
                            return Err(HostError::Denied);
                        }
                        // Reserve before mapping; subsequent BARs/claims cannot overlap.
                        let bar_excluded = s.pci_exclusions(None);
                        crate::pci_device::reserve_bar(owner, i, physical.start, physical.bytes(), f.bars[i] & 8 != 0, &bar_excluded)?;
                        s.devices.get_mut(id)?.bars[i] = Some(DeviceBar {
                            physical,
                            lease: None,
                            prefetchable: f.bars[i]&8!=0,
                        });
                        windows[i] = Some(allowed);
                    }
                    for (i, window) in windows.into_iter().enumerate() {
                        // Reserve every BAR above, but map only registers for
                        // physical bring-up. VRAM apertures need no CPU alias.
                        // The initial PMC page fits the bounded mapping journal;
                        // the complete BAR remains reserved against other owners.
                        let physical_gpu=(parent.is_some() && protocol_reset.is_none()) || protocol_reset==Some(crate::pci_device::ProtocolReset::PcieFlr);
                        if physical_gpu && i != 0 { continue; }
                        if let Some(window) = window {
                            let b = s.devices.get(id)?.bars[i].unwrap();
                            *stage = ClaimStage::BarMap;
                            let lease = s.map_with_window(
                                &self.active,
                                b.physical.start,
                                usize::try_from(if physical_gpu { 4096 } else { b.physical.bytes() })
                                    .map_err(|_| HostError::Invalid)?,
                                Some(window),
                            )?;
                            s.devices.get_mut(id)?.bars[i].as_mut().unwrap().lease = Some(lease);
                        }
                    }
                    s.devices.get_mut(id)?.healthy = true;
                    Ok(id)
                })();
                if result.is_err() {
                    // Do not re-enable or release on any post-mutation error.
                    if reset_proved {
                        crate::pci_device::quarantine_decode(&mut c, f.command as u32, &mut s.poisoned);
                    } else {
                        // A failed reset cannot establish quiescence, even if BME
                        // was cleared. No existing Host handle may resume.
                        s.poisoned = true;
                    }
                }
                result.map(FunctionToken)
            })
        }

        pub(crate) fn device_nvidia_reset(&self,token:&FunctionToken)->Result<()> {
            self.with(|s| {
                use crate::pci_device::Configuration;
                let mut c=s.device_config(token.0)?;
                if c.read(0,false)?!=0x253110de {return Err(HostError::Denied);}
                let result=crate::pci_device::function_reset(&mut c,||s.runtime.now_ns().map_err(runtime_error))
                    .and_then(|_|dma_off(&mut c));
                s.devices.get_mut(token.0)?.memory_enabled=false;
                if result.is_err() {s.devices.get_mut(token.0)?.healthy=false;s.poisoned=true;}
                result
            })
        }
        pub(crate) fn device_dma_preflight(&self, token: &FunctionToken) -> Result<()> {
            let id = token.0;
            self.with(|s| dma_off(&mut s.device_config(id)?))
        }
        /// Copy firmware-owned NVS through its retained direct mapping. Never
        /// interpret a PCI-provided pointer as permission to read ordinary RAM.
        pub(crate) fn copy_firmware_nvs(&self, physical: u64, out: &mut [u8]) -> Result<()> {
            self.with(|s| {
                let span = Span::new(physical, out.len() as u64)?;
                if !s.config.entries.iter().any(|e| e.type_ == limine::memmap::MEMMAP_ACPI_NVS
                    && Span::new(e.base, e.length).is_ok_and(|r| r.contains(span)))
                    || !s.retained.iter().flatten().any(|r| r.contains(span)) {
                    return Err(HostError::Denied);
                }
                let start = physical.checked_add(s.hhdm).ok_or(HostError::Invalid)?;
                start.checked_add(out.len() as u64).ok_or(HostError::Invalid)?;
                for (offset, byte) in out.iter_mut().enumerate() {
                    // SAFETY: this byte lies in the checked retained NVS span.
                    *byte = unsafe { core::ptr::read_volatile((start as usize + offset) as *const u8) };
                }
                Ok(())
            })
        }

        pub(crate) fn device_config_read(
            &self,
            token: &FunctionToken,
            offset: usize,
            w: Width,
        ) -> Result<u32> {
            let id = token.0;
            self.with(|s| {
                crate::pci_device::bounds(4096, offset, w.bytes())?;
                let c = s.device_config(id)?;
                Ok(unsafe { read((c.0 + offset) as *mut u8, memory_width(w)) } as u32)
            })
        }
        pub(crate) fn device_enable_bus_master(&self, token: &FunctionToken) -> Result<()> {
            self.with(|s| {
                use crate::pci_device::Configuration;
                let id = token.0;
                let mut c = s.device_config(id)?;
                dma_off(&mut c)?;
                let d = s.devices.get(id)?;
                if d.borrowed_bars == 0 || d.bars.iter().enumerate().any(|(i,b)|
                    d.borrowed_bars & (1<<i)!=0 && b.is_none_or(|b|b.lease.is_none())) { return Err(HostError::Denied); }
                let command = c.read(4, true)?;
                let result = crate::pci_device::admit_bus_master(&mut c);
                if result.is_err() {
                    s.devices.get_mut(id)?.healthy = false;
                    crate::pci_device::quarantine_decode(&mut c, command, &mut s.poisoned);
                }
                result
            })
        }
        pub(crate) fn device_enable_memory(&self, token: &FunctionToken) -> Result<()> {
            let id = token.0;
            self.with(|s| {
                use crate::pci_device::Configuration;
                let mut c = s.device_config(id)?;
                dma_off(&mut c)?;
                let command = (c.read(4, true)? & !5) | 2;
                let result = c.write(4, true, command).and_then(|_| {
                    if c.read(4, true)? == command {
                        Ok(())
                    } else {
                        Err(HostError::Mapping)
                    }
                });
                // This exclusive claim is the only writer of PCI Command.
                // Publish decode only after the hardware readback succeeds.
                s.devices.get_mut(id)?.memory_enabled = result.is_ok();
                if result.is_err() {
                    s.devices.get_mut(id)?.healthy = false;
                    crate::pci_device::quarantine_decode(&mut c, command, &mut s.poisoned);
                }
                result
            })
        }
        pub(crate) fn device_suspend_d3hot(&self, token: &FunctionToken) -> Result<bool> {
            let id = token.0;
            self.with(|s| {
                let mut c = s.device_config(id)?;
                let suspended = crate::pci_device::suspend_pm_d3hot(&mut c)?;
                if suspended {
                    s.devices.get_mut(id)?.memory_enabled = false;
                }
                Ok(suspended)
            })
        }
        pub(crate) fn device_enable_msi(&self,token:&FunctionToken)->Result<crate::pci_device::MsiRoute> {
            if crate::arch::runtime::current_cpu_index()!=Some(0) {return Err(HostError::Denied);}
            self.with(|s| {
                if s.irq_depth!=0 || s.work_depth!=0 {return Err(HostError::Denied);}
                let mut config=s.device_config(token.0)?;
                let layout=crate::pci_device::prepare_msi(&mut config)?;
                let (binding,message)=s.runtime.allocate_primary_msi().map_err(runtime_error)?;
                // The controller permanently retains this vector even on failure.
                if let Err(error)=crate::pci_device::activate_msi(&mut config,&layout,message.address,message.data) {
                    s.devices.get_mut(token.0)?.healthy=false;
                    return Err(error);
                }
                Ok(crate::pci_device::MsiRoute {source:token.0.get(),layout,binding})
            })
        }
        pub(crate) fn device_disable_msi(&self,token:&FunctionToken,route:&crate::pci_device::MsiRoute)->Result<()> {
            if route.source!=token.0.get() || crate::arch::runtime::current_cpu_index()!=Some(0) {return Err(HostError::Denied);}
            self.with(|s| {
                let mut config=s.device_config(token.0)?;
                let result=crate::pci_device::disable_msi(&mut config,&route.layout);
                if result.is_err() {s.devices.get_mut(token.0)?.healthy=false;}
                result
            })
        }
        pub(crate) fn device_enable_service_msi(&self, token: &FunctionToken, message: aluminos_platform::MsiMessage) -> Result<()> {
            if crate::arch::runtime::current_cpu_index() != Some(0)
                || crate::arch::runtime::host_mask_depth() == 0 { return Err(HostError::Denied); }
            self.with(|s| {
                let mut config = s.device_config(token.0)?;
                let layout = crate::pci_device::prepare_msi(&mut config)?;
                let result = crate::pci_device::activate_msi(&mut config, &layout, message.address, message.data);
                if result.is_err() { s.devices.get_mut(token.0)?.healthy = false; }
                result
            })
        }
        pub(crate) fn device_prepare_msix(&self, token: &FunctionToken) -> Result<crate::pci_device::MsixLayout> {
            if crate::arch::runtime::current_cpu_index() != Some(0)
                || crate::arch::runtime::host_mask_depth() == 0 { return Err(HostError::Denied); }
            self.with(|s| {
                let mut config = s.device_config(token.0)?;
                let device = s.devices.get(token.0)?;
                let bars = core::array::from_fn(|i| device.bars[i]
                    .filter(|b| b.lease.and_then(|id|s.leases.get(id).ok())
                        .is_some_and(|l|l.physical==b.physical) && device.borrowed_bars & (1 << i) != 0)
                    .map(|b| b.physical.bytes()));
                let result = crate::pci_device::prepare_msix(&mut config, bars);
                if result.is_err() { s.devices.get_mut(token.0)?.healthy = false; }
                result
            })
        }
        pub(crate) fn device_activate_msix(&self, token: &FunctionToken, layout: &crate::pci_device::MsixLayout) -> Result<()> {
            if crate::arch::runtime::current_cpu_index() != Some(0)
                || crate::arch::runtime::host_mask_depth() == 0 { return Err(HostError::Denied); }
            self.with(|s| {
                let mut config = s.device_config(token.0)?;
                let result = crate::pci_device::activate_msix(&mut config, layout);
                if result.is_err() { s.devices.get_mut(token.0)?.healthy = false; }
                result
            })
        }
        pub(crate) fn device_bar_length(&self, token: &FunctionToken, index: u8) -> Result<u64> {
            let id = token.0;
            self.with(|s| {
                s.device_config(id)?;
                let bar = s.devices.get(id)?.bars.get(index as usize).copied().flatten().ok_or(HostError::Invalid)?;
                let mapping = s.leases.get(bar.lease.ok_or(HostError::Denied)?)?.physical;
                if mapping.start != bar.physical.start { return Err(HostError::Denied); }
                let mapped = mapping.bytes();
                let resource = s.devices.get_mut(id)?.borrow_bar(index)?;
                Ok(resource.min(mapped))
            })
        }
        pub(crate) fn device_bar_bytes(&self,token:&FunctionToken,index:u8)->Result<u64> {
            self.with(|s| {
                s.device_config(token.0)?;
                Ok(s.devices.get(token.0)?.bars.get(index as usize).copied().flatten().ok_or(HostError::Invalid)?.physical.bytes())
            })
        }
        /// One live BAR borrow excludes window replacement. Existing mappings
        /// remain retained, while their expired lease grants no further access.
        pub(crate) fn device_bar_window(&self, token:&FunctionToken, index:u8, offset:u64, bytes:u64) -> Result<()> {
            self.with(|s| {
                let id=token.0;
                s.device_config(id)?;
                let d=s.devices.get(id)?;
                if index>=6 || d.borrowed_bars & (1<<index)!=0 {return Err(HostError::Denied);}
                let bar=d.bars[index as usize].ok_or(HostError::Invalid)?;
                let requested=bar_window_span(bar.physical,offset,bytes,
                    (crate::boot_store::EXTENSION_WRITES-4) as u64)?;
                let lease=s.map_with_window(&self.active,requested.start,
                    usize::try_from(bytes).map_err(|_|HostError::Invalid)?,Some(bar.physical.pages()?))?;
                if let Some(old)=bar.lease {s.leases.remove(old)?;}
                let d=s.devices.get_mut(id)?;
                d.bars[index as usize].as_mut().unwrap().lease=Some(lease);
                d.borrow_bar(index)?;
                Ok(())
            })
        }
        pub(crate) fn device_release_bar(&self, token: &FunctionToken, index: u8) {
            let id = token.0;
            self.with(|s| {
                s.devices
                    .get_mut(id)
                    .expect("retained function claim")
                    .release_bar(index)
            });
        }
        /// Cache attributes and VA stay retained for the Host lifetime. The
        /// affine lease excludes all other users of this BAR until released.
        pub(crate) fn device_wc_window(&self,token:&FunctionToken,index:u8,offset:u64,bytes:u64)->Result<(NonZeroUsize,usize)> {
            self.with(|s| {
                let id=token.0;s.device_config(id)?;
                let d=s.devices.get(id)?;
                if !d.memory_enabled || index>=6 || d.borrowed_bars&(1<<index)!=0 {return Err(HostError::Denied);}
                let bar=d.bars[index as usize].ok_or(HostError::Invalid)?;
                let requested=bar.wc_span(offset,bytes)?;
                let lease=s.map_with_kind(&self.active,requested.start,
                    usize::try_from(bytes).map_err(|_|HostError::Invalid)?,Some(bar.physical.pages()?),MemoryKind::DeviceWriteCombining)?;
                let pointer=s.leases.get(lease)?.pointer;
                s.devices.get_mut(id)?.borrow_bar(index)?;
                Ok((lease,pointer))
            })
        }
        pub(crate) fn device_release_wc(&self,token:&FunctionToken,index:u8,lease:NonZeroUsize) {
            self.with(|s| {
                let bar=s.devices.get(token.0).expect("retained WC device").accessible_bar(index).expect("owned WC BAR");
                let span=s.leases.get(lease).expect("retained WC lease").physical;
                assert!(bar.physical.contains(span));
                s.leases.remove(lease).expect("owned WC lease");
                s.devices.get_mut(token.0).expect("retained WC device").release_bar(index);
            });
        }
        /// Resolve a live BAR borrow on its bootstrap owner. The caller must
        /// keep that borrow and the PCI function configured for every access.
        pub(crate) fn retained_bar_base(&self, token:&FunctionToken, index:u8, offset:u64, length:u64) -> Result<usize> {
            self.with(|s| {
                let b=s.devices.get(token.0)?.accessible_bar(index)?;
                let lease=s.leases.get(b.lease.ok_or(HostError::Denied)?)?;
                let count=usize::try_from(length).map_err(|_|HostError::Invalid)?;
                let within=bar_window_offset(b.physical,lease.physical,offset,count)?;
                lease.pointer.checked_add(within).ok_or(HostError::Invalid)
            })
        }
        pub(crate) fn device_access(
            &self,
            token: &FunctionToken,
            index: u8,
            offset: u64,
            w: MemoryWidth,
            value: Option<u64>,
        ) -> Result<u64> {
            let id = token.0;
            self.with(|s| {
                let d = s.devices.get(id)?;
                let b = d.accessible_bar(index)?;
                let offset = usize::try_from(offset).map_err(|_| HostError::Invalid)?;
                crate::pci_device::bounds(b.physical.bytes(), offset, width(w))?;
                let l = s.leases.get(b.lease.ok_or(HostError::Denied)?)?;
                let within=bar_window_offset(b.physical,l.physical,offset as u64,width(w))?;
                let p = l.pointer.checked_add(within).ok_or(HostError::Invalid)?;
                if p % width(w) != 0 {
                    return Err(HostError::Invalid);
                }
                match value {
                    Some(v) => {
                        unsafe { write(p as *mut u8, w, v) };
                        Ok(0)
                    }
                    None => Ok(unsafe { read(p as *mut u8, w) }),
                }
            })
        }
    }
    fn width(w: MemoryWidth) -> usize {
        match w {
            MemoryWidth::U8 => 1,
            MemoryWidth::U16 => 2,
            MemoryWidth::U32 => 4,
            MemoryWidth::U64 => 8,
        }
    }
    pub(crate) unsafe fn read(p: *mut u8, w: MemoryWidth) -> u64 {
        let value = unsafe {
            match w {
                MemoryWidth::U8 => p.read_volatile() as u64,
                MemoryWidth::U16 => p.cast::<u16>().read_volatile() as u64,
                MemoryWidth::U32 => p.cast::<u32>().read_volatile() as u64,
                MemoryWidth::U64 => p.cast::<u64>().read_volatile(),
            }
        };
        Barrier::acquire();
        value
    }
    pub(crate) unsafe fn write(p: *mut u8, w: MemoryWidth, v: u64) {
        Barrier::publish();
        unsafe {
            match w {
                MemoryWidth::U8 => p.write_volatile(v as u8),
                MemoryWidth::U16 => p.cast::<u16>().write_volatile(v as u16),
                MemoryWidth::U32 => p.cast::<u32>().write_volatile(v as u32),
                MemoryWidth::U64 => p.cast::<u64>().write_volatile(v),
            }
        };
        Barrier::complete();
    }
    fn memory_width(w: Width) -> MemoryWidth {
        match w {
            Width::U8 => MemoryWidth::U8,
            Width::U16 => MemoryWidth::U16,
            Width::U32 => MemoryWidth::U32,
        }
    }
    unsafe impl Host for BootstrapHost {
        fn allocate(&self, bytes: usize) -> Result<NonNull<u8>> {
            let cpu = crate::arch::runtime::current_cpu_index().ok_or(HostError::Denied)?;
            if !self.admission.shared_read_allowed(cpu) { return Err(HostError::Denied); }
            if cpu == 0 {
                self.with(|s| if s.irq_depth == 0 { Ok(()) } else { Err(HostError::Denied) })?;
            }
            self.heap.allocate(bytes)
        }
        unsafe fn free(&self, p: NonNull<u8>, bytes: usize) {
            let cpu = crate::arch::runtime::current_cpu_index().expect("Host heap CPU admission");
            assert!(self.admission.shared_read_allowed(cpu), "unavailable Host heap");
            if cpu == 0 { self.with(|s| assert_eq!(s.irq_depth, 0, "heap free from IRQ callback")); }
            // SAFETY: Host caller relinquishes all access to this exact live allocation.
            unsafe { self.heap.free(p, bytes); }
        }
        fn map(&self, physical: u64, bytes: usize) -> Result<NonNull<u8>> {
            self.with(|s| {
                if s.irq_depth != 0 {
                    return Err(HostError::Denied);
                }
                if s.claimed(Span::new(physical, bytes as u64)?) { return Err(HostError::Denied); }
                let id = match s.map(&self.active, physical, bytes) {
                    Ok(id) => id,
                    Err(HostError::Denied) => s.map_acpi_nvs(&self.active, physical, bytes)?,
                    Err(err) => return Err(err),
                };
                NonNull::new(s.leases.get(id)?.pointer as *mut u8).ok_or(HostError::Mapping)
            })
        }
        unsafe fn unmap(&self, p: NonNull<u8>, bytes: usize) {
            self.with(|s| {
                let id = s
                    .leases
                    .iter()
                    .find(|(_, l)| {
                        l.pointer == p.as_ptr() as usize && l.physical.bytes() == bytes as u64
                    })
                    .map(|(id, _)| id)
                    .expect("unmap ownership mismatch");
                s.leases.remove(id).unwrap();
            });
            // Mapping/table pages remain reserved. This releases only the exact lease.
        }
        unsafe fn memory_read(&self, p: NonNull<u8>, w: MemoryWidth) -> Result<u64> {
            self.with(|s| {
                s.authorize(p.as_ptr() as usize, width(w), false)?;
                Ok(unsafe { read(p.as_ptr(), w) })
            })
        }
        unsafe fn memory_write(&self, p: NonNull<u8>, w: MemoryWidth, v: u64) -> Result<()> {
            self.with(|s| {
                s.authorize(p.as_ptr() as usize, width(w), true)?;
                unsafe {
                    write(p.as_ptr(), w, v);
                }
                Ok(())
            })
        }
        fn pci_open(&self, address: PciAddress) -> Result<PciDevice> {
            self.with(|s| {
                if s.irq_depth != 0 {
                    return Err(HostError::Denied);
                }
                s.pci.available()?;
                let physical = Mcfg::parse(&s.mcfg[..s.mcfg_len])
                    .map_err(|_| HostError::Invalid)?
                    .configuration_address(address, 0, Width::U32)
                    .map_err(|_| HostError::Denied)?;
                if s.claimed(Span::new(physical, 4096)?) { return Err(HostError::Denied); }
                let lease = s.map(&self.active, physical, 4096)?;
                Ok(PciDevice(s.pci.insert(lease).expect("reserved PCI slot")))
            })
        }
        fn pci_close(&self, d: PciDevice) {
            self.with(|s| {
                let lease = s.pci.remove(d.0).expect("PCI close ownership");
                s.leases.remove(lease).expect("PCI lease");
            });
        }
        fn pci_read(&self, d: &PciDevice, offset: usize, w: Width) -> Result<u32> {
            self.with(|s| {
                let l = s.leases.get(*s.pci.get(d.0)?)?;
                if s.claimed(l.physical) { return Err(HostError::Denied); }
                if offset % w.bytes() != 0 || offset.checked_add(w.bytes()).is_none_or(|n| n > 4096)
                {
                    return Err(HostError::Invalid);
                }
                Ok(unsafe { read((l.pointer + offset) as *mut u8, memory_width(w)) } as u32)
            })
        }
        fn pci_write(&self, d: &PciDevice, offset: usize, w: Width, v: u32) -> Result<()> {
            self.with(|s| {
                let l = s.leases.get(*s.pci.get(d.0)?)?;
                if s.claimed(l.physical) { return Err(HostError::Denied); }
                if offset % w.bytes() != 0 || offset.checked_add(w.bytes()).is_none_or(|n| n > 4096)
                {
                    return Err(HostError::Invalid);
                }
                unsafe {
                    write((l.pointer + offset) as *mut u8, memory_width(w), v as u64);
                }
                Ok(())
            })
        }
        fn io_map(&self, base: u64, bytes: usize) -> Result<IoRange> {
            self.with(|s| {
                s.ports.available()?;
                let span = Span::new(base, bytes as u64)?;
                if span.end > 65536
                    || !s.config.ports.iter().any(|r| r.contains(span))
                    || s.config.excluded_ports.iter().any(|r| r.overlaps(span))
                    || s.ports.iter().any(|(_, p)| p.span.overlaps(span))
                {
                    return Err(HostError::Denied);
                }
                let range = unsafe { s.runtime.claim_ports(span, base as u16, bytes) }
                    .map_err(runtime_error)?;
                Ok(IoRange(
                    s.ports
                        .insert(Port { span, range })
                        .expect("reserved port slot"),
                ))
            })
        }
        fn io_unmap(&self, r: IoRange) {
            self.with(|s| {
                s.ports.remove(r.0).expect("port release ownership");
            });
        }
        fn io_read(&self, r: &IoRange, offset: usize, w: Width) -> Result<u32> {
            self.with(|s| {
                s.runtime
                    .io_read(&s.ports.get(r.0)?.range, offset, w)
                    .map_err(runtime_error)
            })
        }
        fn io_write(&self, r: &IoRange, offset: usize, w: Width, v: u32) -> Result<()> {
            self.with(|s| {
                s.runtime
                    .io_write(&s.ports.get(r.0)?.range, offset, w, v)
                    .map_err(runtime_error)
            })
        }
        fn now_ns(&self) -> u64 {
            if let Some(counter) = &self.counter {
                // No mutable State reference or timer programming authority.
                // Independent admitted CPUs do not borrow CPU0 device State.
                let cpu = crate::arch::runtime::current_cpu_index().expect("Host clock CPU admission");
                assert!(
                    self.admission.independent_clock_allowed(),
                    "unavailable bootstrap Host clock cpu={} poisoned={} busy={}",
                    cpu,
                    self.admission.poisoned.load(Ordering::Acquire),
                    self.admission.busy.load(Ordering::Acquire),
                );
                counter.now_ns().expect("real ACPI clock failed")
            } else {
                self.with(|s| s.runtime.now_ns().expect("real ACPI clock failed"))
            }
        }
        fn stall_us(&self, us: u8) {
            self.delay(us as u64 * 1000, false);
        }
        fn sleep_ms(&self, ms: u64) {
            self.with(|s| {
                assert!(
                    s.irq_depth == 0 && crate::arch::runtime::host_mask_depth() == 0,
                    "sleep in atomic context"
                )
            });
            self.delay(
                ms.checked_mul(1_000_000).expect("sleep duration overflow"),
                true,
            );
        }
        fn thread_id(&self) -> NonZeroUsize {
            NonZeroUsize::new((&self.thread_anchor as *const u8) as usize)
                .expect("permanent bootstrap thread anchor")
        }
        fn disable_interrupts(&self) -> InterruptState {
            disable_mask()
        }
        fn restore_interrupts(&self, state: InterruptState) {
            restore_mask(state).expect("local Host IRQ restoration");
        }
        fn semaphore_create(&self, units: u32) -> Result<Semaphore> {
            self.with(|s| {
                s.semaphores
                    .insert(SemaphoreState::new(units))
                    .map(Semaphore)
            })
        }
        fn semaphore_free(&self, sem: Semaphore) {
            self.with(|s| {
                s.semaphores
                    .get(sem.0)
                    .expect("semaphore ownership")
                    .releasable()
                    .expect("free semaphore with waiters");
                s.semaphores.remove(sem.0).unwrap();
            });
        }
        fn semaphore_wait(&self, sem: &Semaphore, timeout: Wait) -> Result<()> {
            self.with(|s| s.semaphores.get_mut(sem.0)?.enter_wait())?;
            let result = (|| {
                let started = self.now_ns();
                loop {
                    let taken = self.with(|s| Ok(s.semaphores.get_mut(sem.0)?.take()))?;
                    if taken {
                        return Ok(());
                    }
                    match timeout {
                        Wait::Poll => return Err(HostError::Timeout),
                        Wait::Milliseconds(ms)
                            if self
                                .now_ns()
                                .checked_sub(started)
                                .ok_or(HostError::Internal)?
                                >= ms as u64 * 1_000_000 =>
                        {
                            return Err(HostError::Timeout);
                        }
                        _ => {}
                    }
                    self.with(|s| {
                        if s.irq_depth != 0 || crate::arch::runtime::host_mask_depth() != 0 {
                            Err(HostError::Denied)
                        } else {
                            Ok(())
                        }
                    })?;
                    self.dispatch()?;
                    core::hint::spin_loop();
                }
            })();
            self.with(|s| {
                s.semaphores
                    .get_mut(sem.0)
                    .expect("waiting semaphore retained")
                    .leave_wait()
            });
            result
        }
        fn semaphore_signal(&self, sem: &Semaphore) {
            self.with(|s| {
                s.semaphores
                    .get_mut(sem.0)
                    .expect("live semaphore")
                    .signal()
                    .expect("semaphore overflow");
            });
        }
        fn spinlock_create(&self) -> Result<Spinlock> {
            self.with(|s| s.locks.insert(None).map(Spinlock))
        }
        fn spinlock_free(&self, lock: Spinlock) {
            self.with(|s| {
                assert!(
                    s.locks.get(lock.0).expect("live lock").is_none(),
                    "free locked spinlock"
                );
                s.locks.remove(lock.0).unwrap();
            });
        }
        fn spinlock_lock(&self, lock: &Spinlock) -> InterruptState {
            let token=disable_mask().0;
            self.with(|s| {
                assert!(
                    s.locks.get(lock.0).expect("live lock").is_none(),
                    "recursive sole-thread spinlock"
                );
                *s.locks.get_mut(lock.0).unwrap() = Some(token);
                InterruptState(token)
            })
        }
        fn spinlock_unlock(&self, lock: &Spinlock, flags: InterruptState) {
            self.with(|s| {
                assert_eq!(
                    *s.locks.get(lock.0).expect("live lock"),
                    Some(flags.0),
                    "lock/token mismatch"
                );
                // Reject foreign/stale/LIFO-invalid IDs before retiring the
                // logical lock. IRQs touch counters only; no IRQ can enter State.
                *s.locks.get_mut(lock.0).unwrap() = None;
            });
            restore_mask(flags).expect("local spinlock IRQ restoration");
        }
        fn interrupt_install(&self, request: u32, handler: InterruptHandler) -> Result<Interrupt> {
            self.with(|s| {
                let sci = s.sci.ok_or(HostError::Unsupported)?;
                if request != sci.request {
                    return Err(HostError::Unsupported);
                }
                if s.irq
                    .as_ref()
                    .is_some_and(|i| i.callback.is_some() || i.running)
                {
                    return Err(HostError::Denied);
                }
                let id = s
                    .irq_id
                    .checked_add(1)
                    .and_then(NonZeroUsize::new)
                    .ok_or(HostError::NoMemory)?;
                if s.irq.is_none() {
                    let binding = s
                        .runtime
                        .bind(sci.gsi, sci.trigger, sci.polarity)
                        .map_err(runtime_error)?;
                    let seen = s.runtime.count(&binding);
                    s.irq = Some(Irq {
                        binding,
                        callback: None,
                        seen,
                        running: false,
                    });
                }
                let irq = s.irq.as_mut().unwrap();
                irq.seen = s.runtime.count(&irq.binding);
                irq.callback = Some(handler);
                if let Err(e) = s.runtime.unmask(&irq.binding) {
                    irq.callback = None;
                    s.runtime
                        .mask(&irq.binding)
                        .expect("failed SCI install rollback");
                    return Err(runtime_error(e));
                }
                s.irq_id = id.get();
                Ok(Interrupt(id))
            })
        }
        fn interrupt_uninstall(&self, id: &Interrupt) -> Result<()> {
            self.with(|s| {
                if s.irq_id != id.0.get() {
                    return Err(HostError::Invalid);
                }
                let irq = s.irq.as_mut().ok_or(HostError::Invalid)?;
                if irq.callback.is_none() {
                    return Err(HostError::Invalid);
                }
                if irq.running {
                    return Err(HostError::Denied);
                } // never self-join
                s.runtime.mask(&irq.binding).map_err(runtime_error)?;
                irq.callback = None;
                Ok(()) // sole foreground: no callback can be in flight
            })
        }
        fn work_create(&self) -> Result<WorkItem> {
            self.with(|s| {
                s.work
                    .reserve()
                    .map(|id| WorkItem(NonZeroUsize::new(id.get()).unwrap()))
                    .map_err(|_| HostError::NoMemory)
            })
        }
        fn work_free(&self, item: WorkItem) {
            self.with(|s| {
                let id = s.work.resolve(item.0.get()).expect("work ownership");
                s.work.release(id).expect("free pending work");
            });
        }
        fn work_schedule(&self, _kind: WorkKind, item: &WorkItem, work: Work) {
            // Sole bootstrap CPU is the boot CPU for both supported work kinds.
            self.with(|s| {
                let id = s.work.resolve(item.0.get()).expect("work ownership");
                assert!(s.work.enqueue(id, work).is_ok(), "duplicate pending work");
            });
        }
        fn work_completion(&self) -> Result<()> {
            self.with(|s| {
                if s.irq_depth != 0 || s.work_depth != 0 || crate::arch::runtime::host_mask_depth() != 0 {
                    Err(HostError::Denied)
                } else {
                    Ok(())
                }
            })?;
            self.dispatch()
        }
    }
    fn runtime_error(e: crate::arch::runtime::Error) -> HostError {
        match e {
            crate::arch::runtime::Error::Unsupported => HostError::Unsupported,
            crate::arch::runtime::Error::InvalidRange => HostError::Invalid,
            _ => HostError::Internal,
        }
    }
}

// Shared mask-only adapter. It does not borrow BootstrapHost::State or its
// CPU0 device Runtime; the same path is exercised by the focused SMP guest.
#[cfg(not(test))]
pub(crate) fn disable_mask() -> aluminos_acpi::host::InterruptState {
    aluminos_acpi::host::InterruptState(crate::arch::runtime::disable_host_interrupts()
        .expect("local Host mask admission"))
}
#[cfg(not(test))]
pub(crate) fn restore_mask(state: aluminos_acpi::host::InterruptState) -> Result<()> {
    // SAFETY: Host caller ends its critical interval. Architecture validates the
    // opaque CPU/generation/LIFO identity; rejected numbers cannot unmask IRQs.
    unsafe { crate::arch::runtime::restore_host_interrupts(state.0) }.map_err(|_| HostError::Denied)
}

/// Display-class adapter for the retained firmware mapping. Browser code owns
/// this interface just as it owns a device-backed display; mapping admission
/// and cache completion remain in the architecture backend.
#[cfg(not(test))]
pub struct HostDisplay {
    host: &'static BootstrapHost,
    first_present: bool,
    info: aluminos_display::DisplayInfo,
    cache: aluminos_display::CachePolicy,
}
#[cfg(not(test))]
impl HostDisplay {
    fn begin_present(&mut self) {
        if core::mem::take(&mut self.first_present) { crate::boot_console::release_screen(); }
    }

    pub fn new(host: &'static BootstrapHost) -> core::result::Result<Self, aluminos_display::Error> {
        let (info, cache) = host.with_display(|d| (d.info(), d.cache_policy())).map_err(|_| aluminos_display::Error::Device)?;
        Ok(Self { host, info, cache, first_present:true })
    }
}
#[cfg(not(test))]
impl aluminos_display::Display for HostDisplay {
    fn info(&self) -> aluminos_display::DisplayInfo { self.info }
    fn cache_policy(&self) -> aluminos_display::CachePolicy { self.cache }
    fn present(&mut self, frame: &aluminos_scene::Frame) -> core::result::Result<(), aluminos_display::Error> {
        self.begin_present();
        self.host.present_frame(frame)
    }
    fn present_image(&mut self, image: aluminos_scene::Image, damage: &[aluminos_display::DamageRect])
        -> core::result::Result<aluminos_display::Presentation, aluminos_display::Error> {
        self.begin_present();
        self.host.with_display(|d| d.present_image(image, damage)).map_err(|_| aluminos_display::Error::Device)?
    }
}

#[cfg(test)]
mod primary_idle_contract_tests {
    use super::*;
    #[test]
    fn predrain_receipt_does_not_refresh_away_a_delivered_irq() {
        let original=PrimaryIdleEvents {registration:3,sci:Some(10),timer:4};
        assert!(original.unchanged(original,0,0,0,true));
        for current in [PrimaryIdleEvents {sci:Some(11),..original},
            PrimaryIdleEvents {timer:5,..original},PrimaryIdleEvents {registration:4,..original},
            PrimaryIdleEvents {sci:None,..original}] {
            // `drained=true` includes IRQ entry followed by a later foreground
            // update of seen; the original pre-drain count still rejects sleep.
            assert!(!original.unchanged(current,0,0,0,true));
        }
        for (pending,irq,work,drained) in [(1,0,0,true),(0,1,0,true),(0,0,1,true),(0,0,0,false)] {
            assert!(!original.unchanged(original,pending,irq,work,drained));
        }
    }
    #[test]
    fn stale_and_duplicate_completion_cannot_cancel_a_future_compare() {
        let mut state=IdleTimerState::default();
        let lease=state.begin().unwrap();
        let stale=PrimaryIdleLease {owner:lease.owner,generation:lease.generation};
        state.finish(lease).unwrap();
        assert!(!state.matches(&stale));
        let current=state.begin().unwrap();
        assert!(state.finish(stale).is_err());
        assert!(state.matches(&current));
        state.finish(current).unwrap();
        state.generation=u64::MAX;
        assert!(state.begin().is_err());
        assert!(!state.active());
    }
}
