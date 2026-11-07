//! Typed personality runtime. Instantiate the finite C boundaries with export_runtime!
//! for an authentic parent backend; no implicit target backend is provided.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod abi;
pub mod admission;
pub mod activation;
pub mod boundary;
pub mod browser;
pub mod descriptors;
pub mod directory;
mod exports;
pub mod lifecycle;
pub mod memory;
mod range_index;
mod reservations;
pub mod native;
pub mod services;
pub mod threads;
pub mod vm;

pub mod vectored;

mod file_locks;
