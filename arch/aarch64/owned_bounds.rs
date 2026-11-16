//! Vacant address geometry is independent of physical/table capacity.
#![forbid(unsafe_code)]
pub const WINDOW_START: u64 = 0x0000_0400_0000_0000;
pub const WINDOW_END: u64 = 0x0000_1400_0000_0000;
pub const MAX_PAGES: u64 = (WINDOW_END - WINDOW_START) / 4096;
