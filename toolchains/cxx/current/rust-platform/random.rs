// SPDX-License-Identifier: MIT
unsafe extern "C" { fn aluminos_libc_v1_GetEntropy(buffer: *mut u8, length: usize) -> i32; }
pub fn fill_bytes(bytes: &mut [u8]) {
    for chunk in bytes.chunks_mut(256) {
        let status = unsafe { aluminos_libc_v1_GetEntropy(chunk.as_mut_ptr(), chunk.len()) };
        assert_eq!(status, 0, "AluminOS entropy service failed");
    }
}
