extern crate alloc;
use alloc::vec::Vec;
use crate::{Error,status};
use core::ffi::{c_int,c_void};
unsafe extern "C" {
    fn aluminos_ext4_recovery_metadata(bytes:*const c_void,length:usize,capacity:u64,output:*mut c_void)->c_int;
}
/// Private in-memory view only; callers keep the original recovery marker.
/// Never write these bytes to disk or publish a normal filesystem handle.
pub(crate) fn metadata_view(raw:&[u8],capacity:u64)->Result<Vec<u8>,Error> {
    let mut view=Vec::new();view.try_reserve_exact(1024).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;view.resize(1024,0);
    // SAFETY: live input and exclusive exact-sized output, no pointer retention.
    status(unsafe {aluminos_ext4_recovery_metadata(raw.as_ptr().cast(),raw.len(),capacity,view.as_mut_ptr().cast())})?;
    Ok(view)
}
