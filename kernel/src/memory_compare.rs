//! Bounded actual-symbol comparison on owned guarded leases before foreign startup.
use crate::{acpi_host::BootstrapHost, personality_backend::Backend};
use aluminos_acpi::host::Host;
use aluminos_native_services::{MappingAccess, MappingLease, NativeServices};
use core::{ffi::c_void, fmt::Arguments, hint::black_box};
pub(crate) type Compare = unsafe extern "C" fn(*const c_void, *const c_void, usize) -> i32;
unsafe extern "C" {
    fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32;
}
const CAPACITY: usize = 17 * 4096;
fn view(mapping: &mut impl MappingLease) -> &mut [u8] {
    assert_eq!(mapping.access(), MappingAccess::ReadWrite);
    // SAFETY: the exclusive live owned RW lease bounds the slice lifetime;
    // no pointer escapes or foreign task accesses these mappings.
    unsafe { core::slice::from_raw_parts_mut(mapping.base().as_ptr(), mapping.bytes()) }
}
fn compare(f: Compare, a: &[u8], b: &[u8]) -> i32 {
    assert_eq!(a.len(), b.len());
    // SAFETY: both borrowed slices cover the complete readable ranges, including
    // aliasing and empty ranges. The actual linked symbols implement this ABI.
    unsafe { black_box(f)(black_box(a.as_ptr().cast()), black_box(b.as_ptr().cast()), black_box(a.len())) }.signum()
}
fn check(a: &mut [u8], b: &mut [u8]) {
    a.fill(0x80); b.fill(0x80);
    for n in (0..=256).chain([511,512,513,4095,4096,4097,65536]) {
        for ao in 0..16 { for bo in 0..16 {
            // Independent starts exercise all alignment combinations. Exact
            // starts/ends below additionally put both operands against guards.
            check_pair(&mut a[ao..ao+n], &mut b[bo..bo+n]);
        }}
        for (astart,bstart) in [(0,0),(a.len()-n,b.len()-n),(0,b.len()-n),(a.len()-n,0)] {
            check_pair(&mut a[astart..astart+n], &mut b[bstart..bstart+n]);
        }
    }
    // Exercise every possible first-difference position across scalar/SIMD
    // thresholds. A later opposite difference must not override its ordering.
    for n in [16,17,31,32,33,63,64,65,127,128,129,159,160,161,255,256,257,511,512,513] {
        for (ao,bo) in [(0,0),(1,3),(15,7)] {
            let aa=&mut a[ao..ao+n]; let bb=&mut b[bo..bo+n];
            for at in 0..n {
                aa.fill(0x80); bb.fill(0x80);
                aa[at]=0xff; bb[at]=0x7f;
                if at+1<n { aa[n-1]=0; bb[n-1]=0xff; }
                for f in core::iter::once(memcmp as Compare).chain(crate::arch::COMPARE_CANDIDATE) {
                    assert_eq!(compare(f,aa,bb),1);
                    assert_eq!(compare(f,bb,aa),-1);
                }
            }
        }
    }
}
fn check_pair(a: &mut [u8], b: &mut [u8]) {
    for f in core::iter::once(memcmp as Compare).chain(crate::arch::COMPARE_CANDIDATE) {
        assert_eq!(compare(f,a,b),0);
        assert_eq!(compare(f,a,a),0);
        if !a.is_empty() { for at in [0,a.len()/2,a.len()-1] {
            // Unsigned ordering in both directions, with the differing byte
            // crossing the sign bit; magnitude is deliberately unconstrained.
            for (av,bv,sign) in [(0xff,0x7f,1),(0x7f,0xff,-1)] {
                a[at]=av; b[at]=bv;
                assert_eq!(compare(f,a,b),sign);
                a[at]=0x80; b[at]=0x80;
            }
        }}
    }
}
pub fn run(backend: &Backend, host: &BootstrapHost, mut emit: impl FnMut(Arguments<'_>))
    -> aluminos_native_services::Result<()>
{
    emit(format_args!("AluminOS: MEMORY-COMPARE BEGIN v=1 guard-pages=true warmup=3 measured=11"));
    let mut left=backend.benchmark_guarded_mapping(CAPACITY/4096)?;
    let mut right=backend.benchmark_guarded_mapping(CAPACITY/4096)?;
    {
        let a=view(&mut left); let b=view(&mut right);
        check(a,b);
        emit(format_args!("AluminOS: MEMORY-COMPARE CORRECTNESS PASS lengths=264 alignments=256 guard-pairs=4 unsigned-signs=2 alias=true"));
        for n in [8,32,128,256,4096,65536] {
            let iterations=(1048576/n).min(4096);
            for (ao,bo) in [(0,0),(1,0),(1,3)] {
                for (case,at) in [("equal",None),("first",Some(0)),("middle",Some(n/2)),("last",Some(n-1))] {
                    let aa=&mut a[ao..ao+n]; let bb=&mut b[bo..bo+n];
                    aa.fill(0x80); bb.fill(0x80);
                    if let Some(at)=at { aa[at]=0xff; bb[at]=0x7f; }
                    for (name,f) in core::iter::once(("memcmp",memcmp as Compare)).chain(crate::arch::COMPARE_CANDIDATE.map(|f|("candidate",f))) {
                        for trial in -3..11 {
                            let function=black_box(f); let ap=aa.as_ptr().cast::<c_void>(); let bp=bb.as_ptr().cast::<c_void>();
                            let start=host.now_ns();
                            for _ in 0..iterations {
                                // SAFETY: retained owned leases cover both n-byte
                                // immutable ranges throughout this masked loop;
                                // no concurrent task or mutation can invalidate them.
                                black_box(unsafe { black_box(function)(black_box(ap),black_box(bp),black_box(n)) });
                            }
                            let ns=host.now_ns().checked_sub(start).expect("monotonic compare clock");
                            emit(format_args!("{{\"benchmark\":\"native-memory-compare-v1\",\"bytes\":{n},\"left_offset\":{ao},\"right_offset\":{bo},\"case\":\"{case}\",\"implementation\":\"{name}\",\"trial\":{trial},\"iterations\":{iterations},\"ns\":{ns}}}"));
                        }
                    }
                }
            }
        }
    }
    backend.release_mapping(left)?; backend.release_mapping(right)?;
    Ok(())
}
