//! Initial, single-module, variant-I mlibc TLS. Numeric checks confer no authority.
//! Production ownership is AArch64-only; pure arithmetic also runs on Spark hosts.

/// Exact startup-v1.h wire descriptor (18 uint64_t members, no native usize).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcbLayoutV1 {
    pub abi_version: u64,
    pub size: u64,
    pub alignment: u64,
    pub upstream_tp_tcb_offset: u64,
    pub self_pointer: u64,
    pub dtv_size: u64,
    pub dtv_pointers: u64,
    pub tid: u64,
    pub did_exit: u64,
    pub stack_canary: u64,
    pub cancel_bits: u64,
    pub local_keys: u64,
    pub stack_size: u64,
    pub stack_address: u64,
    pub guard_size: u64,
    pub cxa_thread_exit_handlers: u64,
    pub local_key_size: u64,
    pub local_key_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Descriptor,
    Metadata,
    Overflow,
    Identity,
    ImageLength,
    Backing,
    Construction(i32),
}

impl TcbLayoutV1 {
    /// Fail closed for the compiled AArch64 mlibc ABI 7 pin. This comparison does
    /// not authenticate the descriptor or authorize calling the C++ helper.
    pub fn validate(&self) -> Result<(), Error> {
        let expected = Self {
            abi_version: 1, size: 144, alignment: 8, upstream_tp_tcb_offset: 16,
            self_pointer: 0, dtv_size: 8, dtv_pointers: 16, tid: 24, did_exit: 28,
            stack_canary: 32, cancel_bits: 40, local_keys: 104, stack_size: 112,
            stack_address: 120, guard_size: 128, cxa_thread_exit_handlers: 136,
            local_key_size: 16, local_key_count: 1024,
        };
        if *self != expected { return Err(Error::Descriptor); }
        Ok(())
    }
}

/// Values extracted from the final linked ELF's sole PT_TLS. Input bytes are
/// exactly p_filesz bytes starting at p_offset, including initialized padding.
/// Only aligned segment starts are supported; nonzero first-byte offsets fail
/// closed rather than silently disagreeing with the linker's TPOFF relocations.
#[derive(Clone, Copy, Debug)]
pub struct TlsMetadata {
    pub file_size: u64,
    pub memory_size: u64,
    pub alignment: u64,
    pub virtual_address: u64,
    pub file_offset: u64,
}

/// Public numeric result for audit/tests; never accepted as allocation authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub tls_offset: usize,
    pub tcb_offset: usize,
    pub tp_offset: usize,
    pub keys_offset: usize,
    pub dtv_offset: usize,
    pub allocation_size: usize,
    pub alignment: usize,
}
fn add(a: usize, b: usize) -> Result<usize, Error> {
    a.checked_add(b).ok_or(Error::Overflow)
}
fn round(value: usize, alignment: usize) -> Result<usize, Error> {
    Ok(add(value, alignment - 1)? & !(alignment - 1))
}
fn size(value: u64) -> Result<usize, Error> {
    usize::try_from(value).map_err(|_| Error::Overflow)
}
impl Layout {
    pub fn calculate(image: TlsMetadata, descriptor: &TcbLayoutV1) -> Result<Self, Error> {
        descriptor.validate()?;
        if !image.alignment.is_power_of_two() || image.file_size > image.memory_size {
            return Err(Error::Metadata);
        }
        if image.virtual_address % image.alignment != 0 || image.file_offset % image.alignment != 0 {
            return Err(Error::Metadata);
        }
        image.virtual_address.checked_add(image.memory_size).ok_or(Error::Overflow)?;
        image.file_offset.checked_add(image.file_size).ok_or(Error::Overflow)?;
        let alignment = size(image.alignment)?.max(size(descriptor.alignment)?);
        // The pinned accessor computes TCB = TP + 16 - 144. Align TP
        // itself so the linker's local-exec offset round_up(16, p_align)
        // produces correctly aligned TLS even when p_align exceeds 128.
        let tp_offset = round(128, alignment)?;
        let tcb_offset = tp_offset - 128;
        let tls_offset = add(tp_offset, round(16, size(image.alignment)?)?)?;
        let keys_offset = round(add(tls_offset, size(image.memory_size)?)?, 8)?;
        let keys_size = descriptor.local_key_size.checked_mul(descriptor.local_key_count).ok_or(Error::Overflow)?;
        let dtv_offset = round(add(keys_offset, size(keys_size)?)?, 8)?;
        let allocation_size = round(add(dtv_offset, 16)?, 4096)?;
        if allocation_size > isize::MAX as usize { return Err(Error::Overflow); }
        Ok(Self { tls_offset, tcb_offset, tp_offset, keys_offset, dtv_offset, allocation_size, alignment })
    }
}

/// Validated numbers only. Real scheduler/stack/entropy provenance is a separate
/// obligation at Owner::construct; there is deliberately no activation token.
#[derive(Clone, Copy, Debug)]
pub struct InitialThread {
    tid: i32,
    bottom: usize,
    top: usize,
    guard: usize,
    canary: usize,
}
impl InitialThread {
    /// bottom..top is usable stack; guard is the inaccessible range below bottom.
    /// Frames-backed unguarded stacks must report guard=0.
    pub fn new(tid: i32, bottom: usize, top: usize, guard: usize, canary: usize) -> Result<Self, Error> {
        if tid <= 0 || bottom == 0 || top <= bottom || guard > bottom || canary == 0 {
            return Err(Error::Identity);
        }
        Ok(Self { tid, bottom, top, guard, canary })
    }
}

#[cfg(all(target_arch = "aarch64", not(test)))]
pub use owned::Owner;
#[cfg(all(target_arch = "aarch64", not(test)))]
mod owned {
    use super::*;
    use crate::frame_owner::{Frames, Pages};
    use core::{ffi::c_void, mem::ManuallyDrop};

    unsafe extern "C" {
        fn aluminos_libc_construct_tcb_v1(
            storage: *mut c_void, bytes: usize,
            keys: *mut c_void, keys_bytes: usize,
            dtv: *mut *mut c_void, dtv_count: usize,
            tls_image: *mut c_void, canary: usize,
        ) -> i32;
    }

    /// Frozen Rust owner: no slices or mutable aliases escape. C++ may mutate its
    /// TLS/TCB only after the trusted parent installs this TP. Drop deliberately
    /// retains the lease; explicit quiescent reclamation is the only free path.
    /// The underlying Frames/mapping owner must outlive all hardware/C references,
    /// including if this Rust handle is dropped or forgotten.
    pub struct Owner<'a> {
        pages: ManuallyDrop<Pages<'a>>,
        pointer: usize,
        canary: usize,
    }
    impl<'a> Owner<'a> {
        /// Allocate and construct, without installing TPIDR_EL1 or publishing readiness.
        ///
        /// # Safety
        /// Admitted fixed foreground CPU, local interrupts masked through allocation,
        /// helper, population, and all failure rollback; use the real BootstrapHost
        /// or the parent's established bootstrap mask. Concurrent callers require
        /// the synchronized native frame/heap services (ADR0116); this new TLS
        /// backing remains exclusively owned throughout construction.
        /// Frames is the authentic retained RAM authority. image/initialized and
        /// descriptor must come from this exact final AArch64 ELF and its linked
        /// helper, with one static TLS module and resolved local-exec relocations
        /// matching variant I. No replacement helper or symbol interposition.
        /// The final ELF must use aligned PT_TLS start (enforced numerically).
        /// thread must describe the current or authentically prepared scheduler identity, exclusively
        /// retained stack capability (including actual guard coverage), and fresh
        /// secure entropy. Those facts cannot be established from numeric values.
        /// Helper must be callable before TP/constructors, without allocations,
        /// TLS accesses, protected frames, unwinding, or retaining Rust borrows.
        /// Retain Frames, its mappings and the stack for the entire component
        /// lifetime, until no TP or C reference can reach this allocation.
        pub unsafe fn construct(
            frames: &'a Frames,
            image: TlsMetadata,
            initialized: &[u8],
            descriptor: &TcbLayoutV1,
            thread: InitialThread,
        ) -> Result<Self, Error> {
            let layout = Layout::calculate(image, descriptor)?;
            if initialized.len() != size(image.file_size)? { return Err(Error::ImageLength); }
            // Overallocate for virtual alignment: HHDM offset need not preserve
            // physical alignment larger than a page. Never infer VA from PA.
            let reserved = round(add(layout.allocation_size, layout.alignment - 1)?, 4096)?;
            if reserved > isize::MAX as usize { return Err(Error::Overflow); }
            let mut pages = frames.allocate((reserved / 4096) as u64, 1).map_err(|_| Error::Backing)?;
            let (base, pointer) = {
                let bytes = pages.as_bytes_mut();
                let address = bytes.as_mut_ptr() as usize;
                let aligned = round(address, layout.alignment)?;
                let start = aligned.checked_sub(address).ok_or(Error::Overflow)?;
                let end = add(start, layout.allocation_size)?;
                let region = bytes.get_mut(start..end).ok_or(Error::Backing)?;
                region.fill(0); // Includes .tbss and linker-required TLS padding.
                region[layout.tls_offset..add(layout.tls_offset, initialized.len())?]
                    .copy_from_slice(initialized);
                let base = region.as_mut_ptr();
                (base, add(aligned, layout.tcb_offset)?)
            }; // End all Rust references before upstream constructs C++ objects.
            // SAFETY: all offsets derive from checked layout and pinned descriptor,
            // allocation is exclusively owned, aligned and initialized. No mutable
            // Rust view is created after the helper establishes internal pointers.
            // tid is upstream int (4 bytes); stack fields are LP64 (8 bytes).
            unsafe {
                let tcb = base.add(layout.tcb_offset);
                let result = aluminos_libc_construct_tcb_v1(
                    tcb.cast(), descriptor.size as usize,
                    base.add(layout.keys_offset).cast(),
                    (descriptor.local_key_size * descriptor.local_key_count) as usize,
                    base.add(layout.dtv_offset).cast(), 2, base.add(layout.tls_offset).cast(), thread.canary,
                );
                if result != 0 { return Err(Error::Construction(result)); }
                tcb.add(descriptor.tid as usize).cast::<i32>().write(thread.tid);
                tcb.add(descriptor.stack_size as usize).cast::<usize>().write(thread.top - thread.bottom);
                tcb.add(descriptor.stack_address as usize).cast::<usize>().write(thread.bottom);
                tcb.add(descriptor.guard_size as usize).cast::<usize>().write(thread.guard);
            }
            Ok(Self { pages: ManuallyDrop::new(pages), pointer, canary: thread.canary })
        }

        /// Change the owned stack before this TCB is ever scheduled or published.
        /// # Safety
        /// Same authenticated prepared scheduler identity and entropy as construct;
        /// replacement stack is exclusively owned, mapped and guarded as reported.
        /// No CPU or C caller accesses this TCB concurrently. IRQs are masked.
        pub unsafe fn rebind_unstarted_stack(&mut self, thread: InitialThread) {
            let tcb = self.pointer as *mut u8;
            // Pinned descriptor was checked by construct; no arbitrary offsets.
            unsafe {
                tcb.add(112).cast::<usize>().write(thread.top - thread.bottom);
                tcb.add(120).cast::<usize>().write(thread.bottom);
                tcb.add(128).cast::<usize>().write(thread.guard);
            }
        }

        /// Raw TPIDR_EL1 value for the scheduler. It is NOT a libc TCB address.
        /// Numeric observation grants no dereference or installation authority.
        pub fn thread_pointer(&self) -> usize { self.pointer + 128 }
        /// Upstream object address for libc construction/publication/registries.
        pub fn tcb_pointer(&self) -> usize { self.pointer }
        /// Retained seed for the parent's once-only initial publication call.
        pub fn canary(&self) -> usize { self.canary }

        /// # Safety
        /// This TLS owner is quiescent: no CPU/saved context can install this TP, no live
        /// C++ frame, destructor, TLS pointer, joiner or other reference remains.
        /// All required C++ teardown has completed. Authentic same-CPU allocator
        /// exclusion/interrupt masking must cover release, just as construction.
        pub unsafe fn reclaim(mut self) {
            // SAFETY: caller proves quiescence; sole ManuallyDrop extraction.
            unsafe { ManuallyDrop::drop(&mut self.pages); }
        }
    }
}
