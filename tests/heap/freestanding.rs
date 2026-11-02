#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#[path = "../../kernel/src/heap.rs"]
pub mod heap;
#[global_allocator]
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::new();

// Historical module-only link fixture; never executable kernel evidence.
// Fail closed if someone tries to use it without a real architecture owner.
mod arch { pub mod runtime {
    pub fn with_local_interrupts_masked<R>(_: impl FnOnce() -> R) -> R {
        panic!("module-only fixture has no interrupt owner")
    }
}}
