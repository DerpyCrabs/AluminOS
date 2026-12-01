//! Exercise fault selection and post-acquire observation through the runtime parser.
#[path = "../../../kernel/src/block_fault.rs"]
mod observer;
use aluminos_virtio::{Width, queue::Layout};
#[test]
fn block_timeout_observer_only_suppresses_known_completed_read_index() {
    let layout = Layout::new(2, 528).unwrap();
    let request = crate::browser_diagnostics::Diagnostic::parse(Some(b"block-timeout\n"));
    let Some(crate::browser_diagnostics::Diagnostic::Block(crate::browser_diagnostics::BlockMode::Fault(kind))) = request else {panic!("timeout mode")};
    assert_eq!(kind.name(), "timeout");
    let mut observer = observer::Observer::new(layout,kind);
    for actual in [0, 2, 3, 65535] {
        assert_eq!(observer.after_acquire(layout.used + 2, Width::U16, actual), actual);
    }
    assert_eq!(observer.after_acquire(layout.used + 2, Width::U16, 1), 0);
    assert!(matches!(observer::observation(),Some((1,0,n)) if n>0));
    for width in [Width::U8, Width::U32] {
        assert_eq!(observer.after_acquire(layout.used + 2, width, 1), 1);
    }
    for offset in [0, layout.used, layout.used + 4, layout.used + 8] {
        assert_eq!(observer.after_acquire(offset, Width::U16, 1), 1);
    }
}


#[test]
fn diagnostic_runtime_selections_reach_their_observers() {
    use crate::browser_diagnostics::*;
    let parse = |name:&[u8]|Diagnostic::parse(Some(name)).unwrap();
    let local = parse(b"local-desktop\n");
    local.activate_browser_profile();
    assert!(!verbose_diagnostics());
    assert!(!BrowserProfile::owner_probe());
    parse(b"speedometer\n").activate_browser_profile();
    assert!(BrowserProfile::speedometer());
    assert!(verbose_diagnostics());
    select_boot_diagnostic(parse(b"smp-memory\n"));
    assert!(matches!(selected(),Diagnostic::SmpMemory));
    assert!(qualify_cpu_irqs());
    assert_eq!(parse(b"memory-post\n").post_probes().len(),4);
    set_measuring_memory(true);
    assert!(measuring_memory());
    set_measuring_memory(false);
    assert!(!measuring_memory());
    enable_scanout_verification();
    assert!(scanout_verification_requested());
    for (name,expected) in [(b"cxx-ext4\n".as_slice(),Program::Sqlite),
                            (b"profile-ext4\n",Program::Profile),(b"git-ext4\n",Program::Git)] {
        assert!(parse(name)==Diagnostic::Program(expected));
    }
}
