use alloc::vec::Vec;

static INPUT_PRESENTATIONS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static MAX_INPUT_LATENCY_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) fn presented_input() -> (u64, u64) {
    use core::sync::atomic::Ordering::Relaxed;
    (INPUT_PRESENTATIONS.load(Relaxed), MAX_INPUT_LATENCY_NS.load(Relaxed))
}

pub(crate) struct FrameSignals {
    pub publications:Vec<(u64,u64)>,
    pub inputs:Vec<(u64,bool)>,
}
impl FrameSignals {
    #[cfg(any(test,feature="test-browser-mesa"))]
    pub(super) fn complete_outputs(self,ns:u64,outputs:&[(usize,u64)]) {
        for &(start,_) in &self.inputs {
            crate::ux_trace::record(ns,57,0,start,outputs.len() as u64);
            for &(output,frame) in outputs {crate::ux_trace::record(ns,56,output as u64,start,frame);}
        }
        self.complete(ns,!outputs.is_empty());
    }
    pub(super) fn complete(self,ns:u64,presented:bool) {
        for (view,revision) in self.publications {
            crate::ux_trace::record(ns,if revision==0 {9}else{14},view,revision,0);
        }
        use core::sync::atomic::Ordering::Relaxed;
        if presented && self.inputs.iter().any(|&(_, redraw)| redraw) {
            INPUT_PRESENTATIONS.fetch_add(1, Relaxed);
        }
        for (start,redraw) in self.inputs {
            let redraw = redraw && presented;
            if redraw {
                MAX_INPUT_LATENCY_NS.fetch_max(ns.saturating_sub(start),Relaxed);
            }
            crate::ux_trace::record(ns,42,0,start,u64::from(redraw));
        }
    }
}

#[test]
fn requested_redraw_only_counts_after_an_output_frame() {
    let signals = || FrameSignals {
        publications: alloc::vec![(1, 1)],
        inputs: alloc::vec![(10, true)],
    };
    signals().complete_outputs(100, &[]);
    assert_eq!(presented_input(), (0, 0));
    signals().complete_outputs(200, &[(0, 2)]);
    assert_eq!(presented_input(), (1, 190));
}
