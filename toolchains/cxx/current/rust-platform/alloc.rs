// SPDX-License-Identifier: MIT
use crate::alloc::Layout;
unsafe extern "C" {
    fn posix_memalign(out: *mut *mut u8, alignment: usize, size: usize) -> i32;
    fn free(pointer: *mut u8);
}
pub unsafe fn alloc(layout: Layout) -> *mut u8 {
    let mut pointer = crate::ptr::null_mut();
    let status = unsafe { posix_memalign(&mut pointer, layout.align().max(core::mem::size_of::<usize>()), layout.size()) };
    if status == 0 { pointer } else { crate::ptr::null_mut() }
}
pub unsafe fn alloc_zeroed(layout: Layout) -> *mut u8 {
    let pointer = unsafe { alloc(layout) };
    if !pointer.is_null() { unsafe { pointer.write_bytes(0, layout.size()) }; }
    pointer
}
pub unsafe fn dealloc(pointer: *mut u8, _layout: Layout) { unsafe { free(pointer) }; }
pub unsafe fn realloc(pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    unsafe { super::realloc_fallback(pointer, layout, size) }
}
