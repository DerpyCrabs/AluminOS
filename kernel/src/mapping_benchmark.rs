//! Bounded native eager-mapping microbenchmark. Invoked before foreign entry on
//! the registered initial owner stack, with interrupts masked by the caller.
use crate::{acpi_host::BootstrapHost, personality_backend::Backend};
use alloc::vec::Vec;
use aluminos_acpi::host::Host;
use aluminos_native_services::{MappingAccess, MappingLease, NativeServices};
use core::{fmt::Arguments, ptr::{read_volatile, write_volatile}};

const PAGE: usize = 4096;
fn time<T>(host: &BootstrapHost, f: impl FnOnce() -> T) -> (T, u64) {
    let start = host.now_ns();
    let value = f();
    (value, host.now_ns().checked_sub(start).expect("monotonic mapping clock"))
}
fn verify(mapping: &impl MappingLease, bytes: usize) {
    assert_eq!(mapping.base().as_ptr() as usize % PAGE, 0);
    assert_eq!(mapping.bytes(), bytes);
    for offset in (0..bytes).step_by(PAGE) {
        // SAFETY: affine live lease owns this whole page-aligned view. The sole
        // initial task runs under the caller's IRQ mask before foreign entry;
        // no pointers escape, and all accesses end before protection/release.
        unsafe {
            let p = mapping.base().as_ptr().add(offset);
            assert_eq!(read_volatile(p), 0);
            write_volatile(p, 0xa5);
            assert_eq!(read_volatile(p), 0xa5);
            write_volatile(p, 0);
        }
    }
}
fn touch(mapping: &impl MappingLease, full: bool) {
    if full {
        for offset in 0..mapping.bytes() {
            // SAFETY: exclusive live RW lease; each offset is in bounds.
            unsafe { write_volatile(mapping.base().as_ptr().add(offset), 0); }
        }
        for offset in 0..mapping.bytes() {
            // SAFETY: same live lease, retained throughout this bounded loop.
            assert_eq!(unsafe { read_volatile(mapping.base().as_ptr().add(offset)) }, 0);
        }
    } else {
        for offset in (0..mapping.bytes()).step_by(PAGE) {
            // SAFETY: same exclusive, quiescent RW lease as verify; bounds come
            // directly from that lease and no pointer survives this operation.
            unsafe {
                let p = mapping.base().as_ptr().add(offset);
                assert_eq!(read_volatile(p), 0);
                write_volatile(p, 0);
            }
        }
    }
}
pub fn run(backend: &Backend, host: &BootstrapHost, mut emit: impl FnMut(Arguments<'_>))
    -> aluminos_native_services::Result<()>
{
    emit(format_args!("AluminOS: MAPPING-BENCHMARK BEGIN v=1 eager-zero=true permission-faults=not-tested sizes=4 live-cases=3 warmup=3 measured=21 operations=7"));
    for bytes in [4096, 65536, 1048576, 16777216] {
        for live in [1, 64, 512] {
            let mut background = Vec::with_capacity(live - 1);
            for _ in 1..live {
                let mapping = backend.map_zeroed(1, MappingAccess::ReadWrite)?;
                verify(&mapping, PAGE);
                background.push(mapping);
            }
            emit(format_args!("AluminOS: MAPPING-BENCHMARK CELL bytes={bytes} target-pages={} background-owners={} total-live={live}", bytes/PAGE, background.len()));
            for trial in -3..21 {
                let (mapping, map) = time(host, || backend.map_zeroed(bytes / PAGE, MappingAccess::ReadWrite));
                let mut mapping = mapping?;
                assert_eq!(mapping.access(), MappingAccess::ReadWrite);
                assert_eq!(mapping.base().as_ptr() as usize % PAGE, 0);
                assert_eq!(mapping.bytes(), bytes);
                let (_, materialize) = time(host, || touch(&mapping, false));
                verify(&mapping, bytes);
                let (result, protect_ro) = time(host, || backend.protect_mapping(&mut mapping, MappingAccess::ReadOnly));
                result?;
                assert_eq!(mapping.access(), MappingAccess::ReadOnly);
                // Read-only content check uses read access only. Permission
                // enforcement is not claimed without a recoverable fault probe.
                touch_read_only(&mapping);
                let (result, protect_rw) = time(host, || backend.protect_mapping(&mut mapping, MappingAccess::ReadWrite));
                result?;
                verify(&mapping, bytes);
                let (result, release) = time(host, || backend.release_mapping(mapping));
                result?;
                let (result, roundtrip) = time(host, || {
                    let mapping = backend.map_zeroed(bytes / PAGE, MappingAccess::ReadWrite)?;
                    touch(&mapping, false);
                    backend.release_mapping(mapping)
                });
                result?;
                let (result, full_roundtrip) = time(host, || {
                    let mapping = backend.map_zeroed(bytes / PAGE, MappingAccess::ReadWrite)?;
                    touch(&mapping, true);
                    backend.release_mapping(mapping)
                });
                result?;
                // Successful measured paths perform no serial I/O; failures abort before samples.
                for (operation, ns) in [("eager_map", map), ("materialize", materialize),
                    ("protect_ro", protect_ro), ("protect_rw", protect_rw), ("release", release),
                    ("allocate_materialize_release", roundtrip),
                    ("allocate_full_zero_verify_release", full_roundtrip)] {
                    emit(format_args!("{{\"benchmark\":\"native-mapping-v1\",\"bytes\":{bytes},\"live\":{live},\"trial\":{trial},\"operation\":\"{operation}\",\"ns\":{ns}}}"));
                }
            }
            for mapping in background {
                verify(&mapping, PAGE);
                backend.release_mapping(mapping)?;
            }
        }
    }
    Ok(())
}
fn touch_read_only(mapping: &impl MappingLease) {
    for offset in (0..mapping.bytes()).step_by(PAGE) {
        // SAFETY: live immutable lease remains readable; caller masks IRQs and
        // retains sole ownership until these bounded reads complete.
        assert_eq!(unsafe { read_volatile(mapping.base().as_ptr().add(offset)) }, 0);
    }
}
