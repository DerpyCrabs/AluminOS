//! Host-only accounting test. Synthetic timestamps are not latency evidence.
#[path="../../../kernel/src/deadline_trace.rs"]
mod trace;
static REPORT:std::sync::Mutex<String>=std::sync::Mutex::new(String::new());
fn log(args:core::fmt::Arguments<'_>){*REPORT.lock().unwrap()=args.to_string();}
#[test]
fn lateness_crossing_multiple_phases() {
    trace::phase(true,10);
    trace::phase(false,20);
    trace::phase(true,30);
    trace::phase(false,40);
    trace::timer(5,25); // 20 late, 10 scored.
    trace::timer(15,35); // 20 late, 10 scored across two phases.
    for i in 0..478 {
        trace::phase(true,100+i*20);
        trace::phase(false,110+i*20);
    }
    trace::report(log);
    let report=REPORT.lock().unwrap().clone();
    for expected in ["valid=true","phases=480","callbacks=2 ","scored-callbacks=1 ",
        "late-total-ns=40 ","scored-late-ns=20 ","unscored-late-ns=20 "] {
        assert!(report.contains(expected),"{report}: missing {expected}");
    }
    trace::phase(true,20_000);
    trace::report(log);
    assert!(REPORT.lock().unwrap().contains("valid=false"),"overrun must invalidate evidence");
}
