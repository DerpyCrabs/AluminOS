//! Layout checks only; actual privileged context execution belongs in the guest.
#[path = "../../../arch/x86_64/context.rs"]
pub mod x86;
#[test]
fn assembly_offsets_match_rust_layout() {
    use core::mem::{align_of, offset_of, size_of};
    assert_eq!(offset_of!(x86::Context, mxcsr), 64);
    assert_eq!(offset_of!(x86::Context, x87_control), 68);
    assert_eq!(offset_of!(x86::Context, xmm), 80);
    assert_eq!(size_of::<x86::Context>(), 240);
    assert_eq!(align_of::<x86::Context>(), 16);
}

