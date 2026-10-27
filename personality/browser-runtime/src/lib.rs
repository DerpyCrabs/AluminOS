#![no_std]
//! Browser ABI adapter for the native executor. Existing Rust names remain aliases.
mod exports;
pub use aluminos_executor::{Activation, NativeServices, Runtime, Task, queue};
pub use aluminos_executor::Task as BrowserTask;
