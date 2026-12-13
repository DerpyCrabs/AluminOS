//! Exercise the kernel trace with a host lock and deterministic timestamps.
mod local_lock {
    pub struct LocalLock<T>(std::sync::Mutex<T>);
    impl<T> LocalLock<T> {
        pub const fn new(value: T) -> Self { Self(std::sync::Mutex::new(value)) }
        pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R { f(&mut self.0.lock().unwrap()) }
    }
}

#[path = "../../../kernel/src/deadline_trace.rs"]
mod trace;

#[test]
fn score_only_lateness_overlapping_marked_intervals() {
    fn hash(s: &[u8]) -> u64 {
        s.iter().fold(14695981039346656037u64, |v, &b| (v ^ b as u64).wrapping_mul(1099511628211))
    }
    for i in 0..480 {
        trace::user_mark(hash(b"aluminos:deadline:start"), i*10+2);
        trace::user_mark(hash(b"aluminos:deadline:end"), i*10+7);
    }
    trace::timer(1, 14);
    trace::report(|line| {
        let line = line.to_string();
        assert!(line.contains("valid=true phases=480"));
        assert!(line.contains("late-total-ns=13 scored-late-ns=7 unscored-late-ns=6"));
    });
    trace::timer(20, 19);
    trace::report(|line| assert!(line.to_string().contains("valid=false")));
}
