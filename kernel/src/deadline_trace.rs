//! Diagnostic-only phase/dispatch observations; never used for official scores.
#![forbid(unsafe_code)]
#[derive(Clone,Copy)]
struct Interval { begin:u64, end:u64 }
const EMPTY:Interval=Interval {begin:0,end:0};
struct Trace {
    intervals:[Interval;480], count:usize, active:bool, invalid:bool,
    callbacks:u64, scored_callbacks:u64,
    total:u64, scored:u64, max:u64,
}
static TRACE:crate::local_lock::LocalLock<Trace>=crate::local_lock::LocalLock::new(Trace {
    intervals:[EMPTY;480],count:0,active:false,invalid:false,
    callbacks:0,scored_callbacks:0,total:0,scored:0,max:0,
});
const fn mark_hash(name:&[u8])->u64 {
    let mut hash=14695981039346656037u64;
    let mut index=0;
    while index<name.len() { hash=(hash^name[index] as u64).wrapping_mul(1099511628211); index+=1; }
    hash
}
pub(crate) fn user_mark(hash:u64,now:u64) {
    if hash==mark_hash(b"aluminos:deadline:start") {phase(true,now);}
    if hash==mark_hash(b"aluminos:deadline:end") {phase(false,now);}
}
fn phase(begin:bool,now:u64) {
    TRACE.with(|s| {
    if begin {
        if s.active || s.count==480 {s.invalid=true;return;}
        let index=s.count;s.intervals[index]=Interval {begin:now,end:u64::MAX};s.count+=1;s.active=true;
    } else {
        if !s.active {s.invalid=true;return;}
        let index=s.count-1;s.intervals[index].end=now;s.active=false;
    }
    });
}
pub(crate) fn timer(deadline:u64,start:u64) {
    TRACE.with(|s| {
    if start<deadline {s.invalid=true;return;}
    let late=start-deadline;
    let mut scored=0;
    let mut during=false;
    for interval in &s.intervals[..s.count] {
        scored+=start.min(interval.end).saturating_sub(deadline.max(interval.begin));
        during|=start>=interval.begin && start<interval.end;
    }
    s.callbacks+=1;s.scored_callbacks+=u64::from(during);s.total+=late;s.scored+=scored;s.max=s.max.max(late);
    });
}
pub(crate) fn report(log:fn(core::fmt::Arguments<'_>)) {
    let (valid,count,active,callbacks,scored_callbacks,total,scored,max) = TRACE.with(|s|
        (!s.invalid && s.count==480 && !s.active,s.count,s.active,s.callbacks,s.scored_callbacks,s.total,s.scored,s.max));
    log(format_args!("DEADLINE-TRACE diagnostic=true valid={} phases={} active={} callbacks={} scored-callbacks={} late-total-ns={} scored-late-ns={} unscored-late-ns={} late-max-ns={}",
        valid,count,active,callbacks,scored_callbacks,total,scored,total-scored,max));
}
