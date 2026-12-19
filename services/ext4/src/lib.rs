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
/// Nonconsuming scheduling decision for one asynchronous operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    /// Software work or a device completion can be processed immediately.
    Ready,
    /// A real outstanding request has an armed completion notification.
    Pending,
    /// Readiness cannot be classified; revisit through cooperative scheduling.
    Cooperative,
}
impl ProgressState {
    pub(crate) fn from_read_wait(result:Result<bool,Error>)->Result<Self,Error>{
        match result {
            Ok(true)=>Ok(Self::Ready),
            Ok(false)=>Ok(Self::Pending),
            Err(Error::Io(BlockError::Unsupported))=>Ok(Self::Cooperative),
            Err(error)=>Err(error),
        }
    }
}
pub(crate) fn prepare_device_progress<D:BlockDevice>(device:&mut D)->Result<ProgressState,Error>{
    ProgressState::from_read_wait(device.prepare_wait().map_err(Error::Io))
}
mod e4m_ffi;
pub mod service_progress;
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
pub const MAX_PARALLEL_READS:usize=8;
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
pub use file::{MAX_BATCH_STAT_INODES,MAX_GROUP_INODES,MAX_READ_BYTES,MAX_WRITE_BYTES,InspectFile,FileEvent,ReadHandle,ReadMount,ReadSession,WriteSession,FileId,FileKind,ReplyMeta,SessionEvent,Overwrite,Append,Truncate,Rename,Link,Unlink,Create,CreateOptions};

mod listing;
pub use listing::{DirectoryCursor,DirectoryEntry};
mod directory;
pub use directory::InspectDirectory;

mod path;
pub use path::{InspectPath,OpenPath};

mod recovery;
pub use file::{InspectJournal,JournalImage};
pub use recovery::{recover_for_mount,ReplayPlan,ReplayWrite,ReplayDurable,FinishRecovery,Recovered,FinishCheckpoint,DirtyCheckpoint};

mod ledger;
pub use ledger::{ExtentRun, JournalExtentHooks};
pub mod journal;
mod commit;
pub use commit::{OpenJournal,WriteJournal,Commit,Committed,AsyncHomeWrite};

mod orphan;
pub use orphan::{InspectOrphans,OrphanChain,ReclaimOrphan};

pub mod mailbox;

#[cfg(test)]
mod progress_tests {
    use super::*;
    struct Device {ready:Result<bool,BlockError>,submitted:usize,armed:usize}
    impl BlockDevice for Device {
        fn geometry(&self)->aluminos_block::Geometry{aluminos_block::Geometry{sectors:8192,read_only:true}}
        fn queue_depth(&self)->usize{1}
        fn max_transfer_sectors(&self)->u32{8}
        fn supports_flush(&self)->bool{false}
        fn try_read(&mut self,_:u64,_:u32)->Result<(),BlockError>{self.submitted+=1;Ok(())}
        fn try_write(&mut self,_:u64,_:&[u8])->Result<(),BlockError>{panic!("unexpected write")}
        fn try_flush(&mut self)->Result<(),BlockError>{panic!("unexpected flush")}
        fn poll(&mut self)->Result<Option<Completion>,BlockError>{panic!("readiness consumed a completion")}
        fn prepare_wait(&mut self)->Result<bool,BlockError>{self.armed+=1;self.ready}
    }
    fn device(ready:Result<bool,BlockError>)->Device{Device{ready,submitted:0,armed:0}}
    #[test]
    fn metadata_readiness_arms_without_polling_and_preserves_errors(){
        for (ready,expected) in [
            (Ok(true),Ok(ProgressState::Ready)),
            (Ok(false),Ok(ProgressState::Pending)),
            (Err(BlockError::Unsupported),Ok(ProgressState::Cooperative)),
            (Err(BlockError::Device),Err(Error::Io(BlockError::Device))),
        ] {
            let mut inode=ReadInode::start(device(ready),2).unwrap();
            assert_eq!(inode.prepare_progress(),expected);
            assert_eq!(inode.prepare_progress(),expected);
            let disk=inode.into_device();assert_eq!((disk.submitted,disk.armed),(1,2));
            let mut layout=InspectLayout::start(device(ready)).unwrap();
            assert_eq!(layout.prepare_progress(),expected);
            let (disk,_)=layout.into_parts();assert_eq!((disk.submitted,disk.armed),(1,1));
            let mut file=InspectFile::start(device(ready),2).unwrap();
            assert_eq!(file.prepare_progress(),expected);
            let mut directory=InspectDirectory::start(device(ready),2,b"entry").unwrap();
            assert_eq!(directory.prepare_progress(),expected);
        }
    }
}

#[cfg(test)]
mod ledger_tests;
