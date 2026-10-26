#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#[path = "../../kernel/src/heap.rs"]
pub mod heap;
#[global_allocator]
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::new();
