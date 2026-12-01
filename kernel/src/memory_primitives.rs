//! Actual-symbol copy comparison, before foreign startup on the masked owner.
use crate::{acpi_host::BootstrapHost, personality_backend::Backend};
use alloc::vec::Vec;
use aluminos_acpi::host::Host;
use aluminos_native_services::{MappingAccess, MappingLease, NativeServices};
use core::{ffi::c_void, fmt::Arguments, hint::black_box};

pub(crate) type CopyFn = unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> *mut c_void;
unsafe extern "C" {
    fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
}
const PAGE: usize = 4096;
const MAX: usize = 16 * 1024 * 1024;
const CHECK: usize = 8192;

fn view(mapping: &mut impl MappingLease) -> &mut [u8] {
    assert_eq!(mapping.access(), MappingAccess::ReadWrite);
    // SAFETY: caller exclusively borrows the live, owned RW lease. The slice
    // cannot outlive that borrow; no other view or foreign task accesses it.
    unsafe { core::slice::from_raw_parts_mut(mapping.base().as_ptr(), mapping.bytes()) }
}

fn copy(f: CopyFn, dst: &mut [u8], src: &[u8], n: usize) {
    assert!(n <= dst.len() && n <= src.len());
    let expected = dst.as_mut_ptr().cast::<c_void>();
    // SAFETY: safe distinct slice borrows establish disjoint live ranges of n
    // bytes; these ABI-compatible functions must return the destination.
    let result = unsafe { black_box(f)(expected, src.as_ptr().cast(), black_box(n)) };
    assert_eq!(result, expected);
}

fn move_within(f: CopyFn, buf: &mut [u8], dst: usize, src: usize, n: usize) {
    assert!(dst + n <= buf.len() && src + n <= buf.len());
    let base = buf.as_mut_ptr();
    // SAFETY: both ranges belong to this exclusive live buffer, are in bounds,
    // and this helper is used only with overlap-supporting implementations.
    unsafe {
        let expected = base.add(dst).cast::<c_void>();
        assert_eq!(black_box(f)(expected, base.add(src).cast(), black_box(n)), expected);
    }
}

fn pattern(buf: &mut [u8]) {
    for (i, byte) in buf.iter_mut().enumerate() { *byte = (i.wrapping_mul(37) ^ (i >> 7)) as u8; }
}

fn correctness(src: &mut [u8], dst: &mut [u8]) {
    let mut saved = Vec::from(&src[..CHECK]);
    pattern(&mut saved);
    src[..CHECK].copy_from_slice(&saved);
    let mut expected = Vec::from(&dst[..CHECK]);
    let lengths = (0..=256).chain([511, 512, 513, 1023, 1024, 1025, 4095, 4096, 4097]);
    for n in lengths {
        for so in 0..16 {
            for doff in 0..16 {
                for f in core::iter::once(memcpy as CopyFn).chain(crate::arch::COPY_CANDIDATE) {
                    dst[..CHECK].fill(0xa5);
                    expected.fill(0xa5);
                    for i in 0..n { expected[32 + doff + i]=saved[black_box(32 + so + i)]; }
                    copy(f, &mut dst[32 + doff..CHECK], &src[32 + so..CHECK], n);
                    assert_eq!(&dst[..CHECK], expected.as_slice());
                    assert_eq!(&src[..CHECK], saved.as_slice());
                }
            }
            for delta in [0, 1, 7, 15, 16, 63] {
                for (s, d) in [(32 + so, 32 + so + delta), (32 + so + delta, 32 + so)] {
                    for f in core::iter::once(memmove as CopyFn).chain(crate::arch::COPY_CANDIDATE) {
                        dst[..CHECK].copy_from_slice(&saved);
                        expected.copy_from_slice(&saved);
                        for i in 0..n {expected[d+i]=saved[black_box(s+i)];}
                        move_within(f, &mut dst[..CHECK], d, s, n);
                        assert_eq!(&dst[..CHECK], expected.as_slice());
                    }
                }
            }
        }
    }
}

pub fn run(backend: &Backend, host: &BootstrapHost, mut emit: impl FnMut(Arguments<'_>))
    -> aluminos_native_services::Result<()>
{
    emit(format_args!("AluminOS: MEMORY-PRIMITIVES BEGIN v=1 guard-pages=true warmup=3 measured=21"));
    let pages = (MAX + 2 * PAGE) / PAGE;
    let mut source = backend.benchmark_guarded_mapping(pages)?;
    let mut destination = backend.benchmark_guarded_mapping(pages)?;
    {
        let src = view(&mut source);
        let dst = view(&mut destination);
        correctness(src, dst);
        // The backing leases have absent guard pages on both ends. Exercise
        // exact starts/ends, so out-of-range loads/stores fault in the guest.
        for n in (0..=256).chain([511,512,513,1023,1024,1025,4095,4096,4097,16384]) {
            for end in [false,true] {
                let so=if end {src.len()-n} else {0};
                let doff=if end {dst.len()-n} else {0};
                for f in core::iter::once(memcpy as CopyFn).chain(crate::arch::COPY_CANDIDATE) {
                    src[so..so+n].fill(0x37); dst[doff..doff+n].fill(0x92);
                    copy(f,&mut dst[doff..doff+n],&src[so..so+n],n);
                    assert!(dst[doff..doff+n].iter().all(|&v|v==0x37));
                }
            }
        }
        pattern(src);
        dst.fill(0xa5);
        for n in [64, 256, 4096, 65536, 1048576, MAX] {
            let iterations = (MAX / n).min(4096);
            for (so, doff) in [(0, 0), (1, 0), (1, 3)] {
                for (name, function) in [("memcpy", memcpy as CopyFn), ("memmove", memmove as CopyFn)].into_iter().chain(crate::arch::COPY_CANDIDATE.map(|f|("candidate",f))) {
                    let start_src = PAGE + so;
                    let start_dst = PAGE + doff;
                    dst.fill(0xa5);
                    let source_ptr = src[start_src..].as_ptr().cast::<c_void>();
                    let destination_ptr = dst[start_dst..].as_mut_ptr().cast::<c_void>();
                    for trial in -3..21 {
                        let f = black_box(function);
                        let mut returned = destination_ptr;
                        let start = host.now_ns();
                        for _ in 0..iterations {
                            // SAFETY: disjoint retained live RW leases cover n
                            // bytes from both pointers; no slice is accessed
                            // during this call, and all functions share this ABI.
                            returned = unsafe { black_box(f)(black_box(destination_ptr), black_box(source_ptr), black_box(n)) };
                            black_box(returned);
                        }
                        let ns = host.now_ns().checked_sub(start).expect("monotonic copy clock");
                        assert_eq!(returned, destination_ptr);
                        assert_eq!(&dst[start_dst..start_dst + n], &src[start_src..start_src + n]);
                        assert!(dst[..start_dst].iter().all(|&b| b == 0xa5));
                        assert!(dst[start_dst + n..].iter().all(|&b| b == 0xa5));
                        emit(format_args!("{{\"benchmark\":\"memory-primitives-v1\",\"implementation\":\"{name}\",\"bytes\":{n},\"source_offset\":{so},\"destination_offset\":{doff},\"iterations\":{iterations},\"trial\":{trial},\"ns\":{ns}}}"));
                    }
                }
            }
        }
        for (i, &byte) in src.iter().enumerate() {
            assert_eq!(byte, (i.wrapping_mul(37) ^ (i >> 7)) as u8);
        }
    }
    backend.release_mapping(destination)?;
    backend.release_mapping(source)?;
    emit(format_args!("AluminOS: MEMORY-PRIMITIVES PASS v=1"));
    Ok(())
}
