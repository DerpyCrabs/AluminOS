//! Actual-symbol fill baseline on retained guarded memory before foreign startup.
use crate::{acpi_host::BootstrapHost, personality_backend::Backend};
use aluminos_acpi::host::Host;
use aluminos_native_services::{MappingAccess, MappingLease, NativeServices};
use core::{ffi::{c_int, c_void}, fmt::Arguments, hint::black_box};

pub(crate) type FillFn = unsafe extern "C" fn(*mut c_void, c_int, usize) -> *mut c_void;
unsafe extern "C" {
    fn memset(dst: *mut c_void, value: c_int, n: usize) -> *mut c_void;
}
const PAGE: usize = 4096;
const MAX: usize = 16 * 1024 * 1024;
const CHECK: usize = 32768;
const CANARY: u8 = 0x6d;

fn view(mapping: &mut impl MappingLease) -> &mut [u8] {
    assert_eq!(mapping.access(), MappingAccess::ReadWrite);
    // SAFETY: this exclusive borrow of a live owned RW lease bounds the slice
    // lifetime. No other view or foreign task accesses the mapping.
    unsafe { core::slice::from_raw_parts_mut(mapping.base().as_ptr(), mapping.bytes()) }
}

fn fill(function: FillFn, destination: &mut [u8], value: c_int) {
    let expected = destination.as_mut_ptr().cast::<c_void>();
    // SAFETY: the exclusive borrowed slice covers the complete writable range;
    // the linked C memset symbol accepts this ABI and returns its destination.
    let returned = unsafe { black_box(function)(expected, black_box(value), black_box(destination.len())) };
    assert_eq!(returned, expected);
}

fn check_range(bytes: &[u8], start: usize, n: usize, value: c_int) {
    assert!(bytes[..start].iter().all(|&byte| byte == CANARY));
    assert!(bytes[start..start + n].iter().all(|&byte| byte == value as u8));
    assert!(bytes[start + n..].iter().all(|&byte| byte == CANARY));
}

fn correctness(bytes: &mut [u8], function: FillFn) {
    for n in (0..=256).chain([511, 512, 513, 1023, 1024, 1025, 4095, 4096, 4097, 16384]) {
        for offset in 0..16 {
            for end in [false, true] {
                let window = if end {
                    let len = bytes.len();
                    &mut bytes[len - CHECK..]
                } else {
                    &mut bytes[..CHECK]
                };
                let start = if end { CHECK - n - offset } else { offset };
                for value in [0, 0xa5, 0x1ff, 0x100, -256, -1] {
                    window.fill(CANARY);
                    fill(function, &mut window[start..start + n], value);
                    check_range(window, start, n, value);
                }
            }
        }
    }
}

pub fn run(backend: &Backend, host: &BootstrapHost, mut emit: impl FnMut(Arguments<'_>))
    -> aluminos_native_services::Result<()>
{
    emit(format_args!("AluminOS: MEMORY-FILL BEGIN v=2 guard-pages=true warmup=3 measured=21"));
    let mut mapping = backend.benchmark_guarded_mapping((MAX + 2 * PAGE) / PAGE)?;
    {
        let bytes = view(&mut mapping);
        correctness(bytes, memset as FillFn);
        if let Some(candidate)=crate::arch::FILL_CANDIDATE {correctness(bytes,candidate);}
        for n in [64, 256, 4096, 65536, 1048576, MAX] {
            let iterations = (MAX / n).min(4096);
            for offset in [0, 1, 3] {
                let start_dst = PAGE + offset;
                for value in [0, 0xa5] {
                    for (name, candidate) in core::iter::once(("memset",memset as FillFn)).chain(crate::arch::FILL_CANDIDATE.map(|f|("candidate",f))) {
                    for trial in -3..21 {
                        bytes.fill(CANARY);
                        let destination = bytes[start_dst..start_dst + n].as_mut_ptr().cast::<c_void>();
                        let function = black_box(candidate);
                        let mut returned = destination;
                        let start = host.now_ns();
                        for _ in 0..iterations {
                            // SAFETY: the retained exclusive RW lease covers n
                            // bytes at destination. No slice is accessed during
                            // the call; the actual linked symbol has this ABI.
                            returned = unsafe { black_box(function)(black_box(destination), black_box(value), black_box(n)) };
                            black_box(returned);
                        }
                        let ns = host.now_ns().checked_sub(start).expect("monotonic fill clock");
                        assert_eq!(returned, destination);
                        check_range(bytes, start_dst, n, value);
                        emit(format_args!("{{\"benchmark\":\"memory-fill-v1\",\"implementation\":\"{name}\",\"bytes\":{n},\"destination_offset\":{offset},\"value\":{value},\"iterations\":{iterations},\"trial\":{trial},\"ns\":{ns}}}"));
                    }
                    }
                }
            }
        }
    }
    backend.release_mapping(mapping)?;
    emit(format_args!("AluminOS: MEMORY-FILL PASS v=2"));
    Ok(())
}
