#![no_std]
#![feature(allocator_ext)]
//! Native I/O ownership for the Linux ext4 port. Superblock admission is not
//! mounting: group tables, reserved ranges, inode identity and recovery must be
//! admitted before a filesystem handle can be published.
use aluminos_block::{BlockDevice, Completion, Error as BlockError};
use core::ffi::{c_int, c_void};

unsafe extern "C" {
    fn aluminos_ext4_probe(bytes: *const c_void, length: usize, device_bytes: u64, blocks: *mut u64) -> c_int;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Io(BlockError), Corrupt, Unsupported, State, Denied, NotFound, NotDirectory, NotSymlink, NotEmpty, Exists, TooManyLinks, SymlinkLoop, NoSpace, RecoveryRequired }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Superblock { pub blocks: u64, pub block_bytes: u32 }

/// Owns the device while its request is outstanding. Each poll performs at
/// most one completion check; it never spins, sleeps or takes a global lock.
/// Dropping an unfinished operation drops the device owner, whose transport
/// contract must retain/quarantine DMA rather than cancel it implicitly.
pub struct Probe<D: BlockDevice> { device: D, capacity: u64, terminal: bool }
impl<D: BlockDevice> Probe<D> {
    pub fn start(mut device: D) -> Result<Self, Error> {
        let capacity = device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        if capacity < 2048 || device.max_transfer_sectors() < 2 { return Err(Error::Unsupported); }
        device.try_read(2, 2).map_err(Error::Io)?;
        Ok(Self { device, capacity, terminal: false })
    }
    pub fn poll(&mut self) -> Result<Option<Superblock>, Error> {
        if self.terminal { return Err(Error::State); }
        let completion = match self.device.poll() {
            Ok(None) => return Ok(None),
            Ok(Some(done)) => done,
            Err(error) => { self.terminal = true; return Err(Error::Io(error)); }
        };
        self.terminal = true;
        let Completion::Read { sector: 2, data } = completion else { return Err(Error::Corrupt); };
        if data.len() != 1024 { return Err(Error::Corrupt); }
        let mut blocks = 0;
        // SAFETY: the owned input lives for the call and has exactly the required
        // length; output is an exclusive u64. C copies before interpreting disk
        // structures, so Vec alignment is immaterial. No pointers are retained.
        let status = unsafe { aluminos_ext4_probe(data.as_ptr().cast(), data.len(), self.capacity, &mut blocks) };
        match status {
            0 => Ok(Some(Superblock { blocks, block_bytes: 4096 })),
            -95 => Err(Error::Unsupported),
            _ => Err(Error::Corrupt),
        }
    }
}

/// Bounded cooperative regular-file reads; all mutation requests are barriers.
pub const MAX_PARALLEL_READS:usize=4;
pub mod owner;
mod owner_path;
mod metadata;
pub use metadata::{Metadata,Timestamp};
mod inode;
pub use inode::{Inode, ReadInode};
fn status(code: c_int) -> Result<(), Error> {
    match code { 0=>Ok(()), -13=>Err(Error::Denied), -95=>Err(Error::Unsupported), -2=>Err(Error::NotFound), -17=>Err(Error::Exists), -31=>Err(Error::TooManyLinks), -28=>Err(Error::NoSpace), -117=>Err(Error::RecoveryRequired), _=>Err(Error::Corrupt) }
}
mod layout;
pub use layout::{InspectLayout,ReservedRanges};
mod file;
pub use file::resolve::{OpenKind,OpenAccess};
pub use file::{MAX_READ_BYTES,InspectFile,FileEvent,ReadHandle,ReadMount,ReadSession,WriteSession,FileId,FileKind,SessionEvent,Overwrite,Append,Truncate,Rename,Link,Unlink,Create,CreateOptions};

mod listing;
pub use listing::{DirectoryCursor,DirectoryEntry};
mod directory;
pub use directory::InspectDirectory;

mod path;
pub use path::{InspectPath,OpenPath};

mod recovery;
pub use file::{InspectJournal,JournalImage};
pub use recovery::{ReplayPlan,ReplayWrite,ReplayDurable,FinishRecovery,Recovered,FinishCheckpoint,DirtyCheckpoint};

pub mod journal;
mod commit;
pub use commit::{OpenJournal,WriteJournal,Commit,Committed};

mod orphan;
pub use orphan::{InspectOrphans,OrphanChain,ReclaimOrphan};

pub mod mailbox;
