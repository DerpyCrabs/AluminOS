#![no_std]
#![deny(unsafe_code)]
//! Architecture-independent address domains and 4 KiB mapping geometry.
//! Addresses identify locations; they are not allocation or ownership capabilities.
//!
//! Address domains cannot be implicitly exchanged:
//! ```compile_fail
//! use aluminos_memory::{PhysAddr, VirtAddr};
//! let virtual_address: VirtAddr = PhysAddr::new(4096).into();
//! ```
//! DMA addresses can only come from a future DMA mapper, not a physical cast:
//! ```compile_fail
//! use aluminos_memory::{DmaAddr, PhysAddr};
//! let dma: DmaAddr = PhysAddr::new(4096).into();
//! ```

pub const PAGE_SIZE: u64 = 4096;

macro_rules! address {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub struct $name(u64);
        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }
            pub const fn get(self) -> u64 {
                self.0
            }
            pub const fn checked_add(self, bytes: u64) -> Option<Self> {
                match self.0.checked_add(bytes) {
                    Some(value) => Some(Self(value)),
                    None => None,
                }
            }
        }
    };
}
address!(PhysAddr);
address!(VirtAddr);

/// Device-visible address minted only by an admitted native DMA mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaAddr(u64);
impl DmaAddr {
    /// # Safety
    /// Only an admitted native mapper may mint this address after validating
    /// the complete owned extent, domain, translation and device address mask.
    /// The mapper must retain backing ownership through device use; this number
    /// alone grants no CPU access, mapping or transfer authority.
    #[allow(unsafe_code)]
    pub unsafe fn from_admitted_mapping(address: u64) -> Self {
        Self(address)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeError {
    Empty,
    Unaligned,
    Overflow,
}

macro_rules! page_range {
    ($name:ident, $address:ident) => {
        /// A nonempty, page-aligned half-open interval in one address domain.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name {
            start: $address,
            end: $address,
        }
        impl $name {
            pub fn new(start: $address, length: u64) -> Result<Self, RangeError> {
                if length == 0 {
                    return Err(RangeError::Empty);
                }
                if start.get() % PAGE_SIZE != 0 || length % PAGE_SIZE != 0 {
                    return Err(RangeError::Unaligned);
                }
                let end = start.checked_add(length).ok_or(RangeError::Overflow)?;
                Ok(Self { start, end })
            }
            pub const fn start(self) -> $address {
                self.start
            }
            pub const fn end(self) -> $address {
                self.end
            }
            pub const fn page_count(self) -> u64 {
                (self.end.get() - self.start.get()) / PAGE_SIZE
            }
            pub const fn contains(self, address: $address) -> bool {
                self.start.get() <= address.get() && address.get() < self.end.get()
            }
            pub const fn overlaps(self, other: Self) -> bool {
                self.start.get() < other.end.get() && other.start.get() < self.end.get()
            }
            pub fn page(self, index: u64) -> Option<$address> {
                if index >= self.page_count() {
                    return None;
                }
                self.start.checked_add(index.checked_mul(PAGE_SIZE)?)
            }
        }
    };
}
page_range!(PhysRange, PhysAddr);
page_range!(VirtRange, VirtAddr);

mod manifest;
pub use manifest::{Manifest, ManifestError, Mapping, MemoryKind, Permissions};

pub mod tables;

pub mod boot;
pub mod frames;
