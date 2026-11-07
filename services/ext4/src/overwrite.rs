//! Within-EOF entry point to the common journaled writer.
use aluminos_block::BlockDevice;
use crate::{Append,Error,ReadHandle};

pub type Overwrite<D> = Append<D>;
impl<D:BlockDevice> ReadHandle<D> {
    /// Write within the current size, allocating a supported hole when needed.
    /// Data, allocation and inode changes share one journal transaction.
    pub fn overwrite_at(self,offset:u64,input:&[u8],seconds:u64,nanoseconds:u32)->Result<Overwrite<D>,Error> {
        if offset.checked_add(input.len() as u64).is_none_or(|end|end>self.len()){return Err(Error::Unsupported)}
        self.write_allocating_at(offset,input,seconds,nanoseconds)
    }
}
