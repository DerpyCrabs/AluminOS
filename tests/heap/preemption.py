#!/usr/bin/env python3
"""Exercise production heap lock/mask order with deterministic interrupt delivery.

Generate under target/ and run rustc --test on an assigned build host. --unmasked
is a negative control: retain the old allocator's unprotected lock acquisition.
Only the privileged architecture mask is substituted; allocator code is retained.
"""
import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def generate(output, unmasked=False):
    output = Path(output).resolve()
    if not any(output.is_relative_to(ROOT / name) for name in ('target', 'artifacts')):
        raise ValueError('ignored output required')
    output.mkdir(parents=True, exist_ok=False)
    source = (ROOT / 'kernel/src/heap.rs').read_text()
    source = source.replace('#[cfg(not(test))]', '#[cfg(any())]' if unmasked else '#[cfg(all())]')
    source = source.replace('#[cfg(test)]', '#[cfg(all())]' if unmasked else '#[cfg(any())]')
    marker = '    fn with_locked_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {'
    assert source.count(marker) == 1
    source = source.replace(marker, marker + '\n        assert!(!crate::arch::runtime::enabled(), "heap lock entered with preemption enabled");')
    (output / 'heap.rs').write_text(source + r'''
#[cfg(test)]
pub(crate) mod mask_tests {
    use super::*;
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    pub fn restored(enabled: bool) {
        assert!(!HEAP.locked.load(Ordering::Acquire), "interrupt restored before lock release");
        // Deliver a pending allocating task immediately on unmask. This must
        // be able to enter the same allocator instead of spinning forever.
        if enabled { let _ = HEAP.capacity_bytes(); }
    }
    #[test]
    fn implicit_destruction_nested_masks_and_unwind_release_before_reschedule() {
        let start = &HEAP as *const _ as u64;
        unsafe { HEAP.init(start, start + core::mem::size_of::<BootstrapHeap>() as u64).unwrap(); }
        assert!(crate::arch::runtime::enabled());
        let layout = Layout::from_size_align(128, 16).unwrap();
        unsafe { let p = HEAP.alloc(layout); assert!(!p.is_null()); HEAP.dealloc(p, layout); }
        crate::arch::runtime::with_local_interrupts_masked(|| {
            let _ = HEAP.capacity_bytes();
            assert!(!crate::arch::runtime::enabled());
        });
        let failed = std::panic::catch_unwind(|| HEAP.with_state(|_| panic!("release on unwind")));
        assert!(failed.is_err());
        assert!(crate::arch::runtime::enabled());
        assert!(!HEAP.locked.load(Ordering::Acquire));
    }
}
''')
    (output / 'heap_index.rs').write_bytes((ROOT / 'kernel/src/heap_index.rs').read_bytes())
    (output / 'tests.rs').write_text(r'''
mod heap;
mod arch { pub mod runtime {
    use std::cell::Cell;
    thread_local! {
        static ENABLED: Cell<bool> = const { Cell::new(true) };
        static DELIVERING: Cell<bool> = const { Cell::new(false) };
    }
    pub fn enabled() -> bool { ENABLED.get() }
    pub fn with_local_interrupts_masked<R>(operation: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                ENABLED.set(self.0);
                if !DELIVERING.replace(true) {
                    crate::heap::mask_tests::restored(self.0);
                    DELIVERING.set(false);
                }
            }
        }
        let _mask = Restore(ENABLED.replace(false));
        operation()
    }
}}
''')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--unmasked', action='store_true')
    args = parser.parse_args()
    generate(args.output, args.unmasked)
