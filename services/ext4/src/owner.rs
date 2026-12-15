#![forbid(unsafe_code)]
//! Task-owned filesystem request dispatcher with conflict-aware queue
//! overtaking and concurrent read-vs-mutation execution over `Mux<D>`.
//! Admission and completion transfer owned values; only poll touches the
//! session/device. No locks or waits here.
extern crate alloc;
use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_block::BlockDevice;
use crate::{
    file::session::{ActiveConflict, mux::PumpResult},
    CreateOptions, DirectoryCursor, Error, FileId, ReplyMeta, SessionEvent, WriteSession,
};

pub const MAX_REQUESTS: usize = 32;
pub const MAX_PAYLOAD_BYTES: usize = 256 * crate::MAX_READ_BYTES;
const _: () = assert!(MAX_PAYLOAD_BYTES >= crate::MAX_WRITE_BYTES);
const MAX_CONSECUTIVE_OVERTAKES: usize = 8;

#[derive(Default,Clone,Copy,Debug,PartialEq,Eq)]
pub struct ReadStats {
    pub started: u64,
    pub peak_active: usize,
    pub barrier_waits: u64,
    pub ra_issued_pages: u64,
    pub ra_consumed_pages: u64,
}
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId { owner: u64, sequence: u64 }

/// Owned or shared immutable write payload for zero-copy page-cache writeback.
pub enum WriteBytes {
    Owned(Vec<u8>),
    Shared(alloc::sync::Arc<Vec<u8>>),
    Buffer(aluminos_block::ReadBuffer),
}

impl Default for WriteBytes {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}

impl From<Vec<u8>> for WriteBytes {
    fn from(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }
}

impl From<alloc::sync::Arc<Vec<u8>>> for WriteBytes {
    fn from(v: alloc::sync::Arc<Vec<u8>>) -> Self {
        Self::Shared(v)
    }
}

impl From<aluminos_block::ReadBuffer> for WriteBytes {
    fn from(buf: aluminos_block::ReadBuffer) -> Self {
        Self::Buffer(buf)
    }
}

impl core::ops::Deref for WriteBytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v.as_slice(),
            Self::Shared(v) => v.as_slice(),
            Self::Buffer(b) => b.as_ref(),
        }
    }
}

impl WriteBytes {
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::Shared(v) => v.len(),
            Self::Buffer(b) => b.len(),
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        match self {
            Self::Owned(v) => v.capacity(),
            Self::Shared(v) => v.len(),
            Self::Buffer(b) => b.len(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn shared_slice(&self, range: core::ops::Range<usize>) -> Result<Option<aluminos_block::ReadBuffer>, Error> {
        match self {
            Self::Owned(_) => Ok(None),
            Self::Shared(arc) => {
                let mut buf = aluminos_block::ReadBuffer::from_shared_vec(alloc::sync::Arc::clone(arc));
                buf.slice(range).map(Some).map_err(Error::Io)
            }
            Self::Buffer(rb) => {
                let mut clone = rb.clone();
                clone.slice(range).map(Some).map_err(Error::Io)
            }
        }
    }

    pub fn try_into_vec(self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Owned(v) => Ok(v),
            Self::Shared(arc) => match alloc::sync::Arc::try_unwrap(arc) {
                Ok(v) => Ok(v),
                Err(arc) => {
                    let mut out = Vec::new();
                    out.try_reserve_exact(arc.len())
                        .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                    out.extend_from_slice(arc.as_slice());
                    Ok(out)
                }
            },
            Self::Buffer(rb) => rb.into_vec().map_err(Error::Io),
        }
    }
}

/// One `(offset, bytes)` run inside a batched write request.
pub struct WriteRun {
    pub offset: u64,
    pub bytes: WriteBytes,
}

/// One open file's write runs (and optional sparse `min_size` extension) inside
/// a `Request::WriteBatch` group-commit transaction.
pub struct WriteBatchEntry {
    pub file: FileId,
    pub runs: Vec<WriteRun>,
    pub min_size: Option<u64>,
}

pub enum Request {
    OpenChecked { path: String, kind: crate::OpenKind, follow: bool, access: crate::OpenAccess },
    Open { path: String, kind: crate::OpenKind, follow: bool },
    OpenInode(u32),
    OpenRelativeChecked { parent: FileId, path: String, kind: crate::OpenKind, follow: bool, access: crate::OpenAccess },
    OpenRelative { parent: FileId, path: String, kind: crate::OpenKind, follow: bool },
    Metadata(FileId),
    DirectoryPath(FileId),
    PathMetadataChecked { path: String, follow: bool, access: crate::OpenAccess },
    RelativeMetadataChecked { parent: FileId, path: String, follow: bool, access: crate::OpenAccess },
    PathMetadata { path: String, follow: bool },
    RelativeMetadata { parent: FileId, path: String, follow: bool },
    Read { file: FileId, offset: u64, length: usize },
    ReadDirectory { file: FileId, cursor: Option<DirectoryCursor> },
    BatchStatInodes { file: FileId, inodes: Vec<u32>, access: Option<crate::OpenAccess> },
    ReadLinkChecked { directory:FileId,name:String,access:crate::OpenAccess },
    ReadLink { directory: FileId, name: String },
    /// Lookup and optional creation complete before another request executes.
    /// A creation-only policy error is applied only when the name is absent.
    OpenOrCreateChecked { directory: FileId, name: String, create: Result<CreateOptions,Error>, access: crate::OpenAccess, follow: bool },
    /// Single-RPC path-based open-or-create (opens parent dir internally and closes it on completion).
    OpenOrCreatePathChecked { parent: String, name: String, create: Result<CreateOptions,Error>, access: crate::OpenAccess, follow: bool },
    /// Exclusive regular-file creation and open without interleaved requests.
    CreateOpenChecked { directory: FileId, name: String, options: CreateOptions, access: crate::OpenAccess },
    CreateOpen { directory: FileId, name: String, options: CreateOptions },
    CreateChecked { directory: FileId, name: String, options: CreateOptions, access: crate::OpenAccess },
    /// Single-RPC path-based exclusive directory/file creation.
    CreatePathChecked { parent: String, name: String, options: CreateOptions, access: crate::OpenAccess },
    Create { directory: FileId, name: String, options: CreateOptions },
    Symlink { directory: FileId, name: String, target: Vec<u8>, options: CreateOptions },
    /// None appends; Some writes existing bytes or extends EOF, including a sparse gap.
    Write { file: FileId, offset: Option<u64>, bytes: Vec<u8>, seconds: u64, nanos: u32 },
    /// Multi-run / multi-inode batched writeback committed in a single JBD2
    /// transaction (`1 FLUSH + 1 FUA` on NVMe, `2 FLUSH` on non-FUA).
    WriteBatch { entries: Vec<WriteBatchEntry>, seconds: u64, nanos: u32 },
    Chmod { file: FileId, uid: u32, mode: u16, seconds: u64, nanos: u32 },
    Truncate { file: FileId, size: u64, seconds: u64, nanos: u32 },
    RenameChecked { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32, access: crate::OpenAccess },
    RenameNoReplace { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32 },
    Link { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32 },
    RemoveChecked { directory: FileId, name: String, directory_entry: bool, seconds: u64, nanos: u32, access: crate::OpenAccess },
    /// Single-RPC path-based unlink/rmdir (opens parent dir internally and closes it on completion).
    RemovePathChecked { parent: String, name: String, directory_entry: bool, seconds: u64, nanos: u32, access: crate::OpenAccess },
    Remove { directory: FileId, name: String, directory_entry: bool, seconds: u64, nanos: u32 },
    Sync { file: FileId, data_only: bool },
    Close(FileId),
}
impl Request {
    fn is_read_only_metadata(&self) -> bool {
        matches!(
            self,
            Self::OpenChecked { .. }
                | Self::Open { .. }
                | Self::OpenInode(_)
                | Self::OpenRelativeChecked { .. }
                | Self::OpenRelative { .. }
                | Self::Metadata(_)
                | Self::DirectoryPath(_)
                | Self::PathMetadataChecked { .. }
                | Self::RelativeMetadataChecked { .. }
                | Self::PathMetadata { .. }
                | Self::RelativeMetadata { .. }
                | Self::ReadDirectory { .. }
                | Self::BatchStatInodes { .. }
                | Self::ReadLinkChecked { .. }
                | Self::ReadLink { .. }
        )
    }

    fn is_namespace_mutation(&self) -> bool {
        matches!(
            self,
            Self::OpenOrCreateChecked { .. }
                | Self::OpenOrCreatePathChecked { .. }
                | Self::CreateOpenChecked { .. }
                | Self::CreateOpen { .. }
                | Self::CreateChecked { .. }
                | Self::CreatePathChecked { .. }
                | Self::Create { .. }
                | Self::Symlink { .. }
                | Self::RenameChecked { .. }
                | Self::RenameNoReplace { .. }
                | Self::Link { .. }
                | Self::RemoveChecked { .. }
                | Self::RemovePathChecked { .. }
                | Self::Remove { .. }
        )
    }

    fn file_mutation_target(&self) -> Option<FileId> {
        match self {
            Self::Write { file, .. }
            | Self::Chmod { file, .. }
            | Self::Truncate { file, .. }
            | Self::Sync { file, .. }
            | Self::Close(file) => Some(*file),
            Self::WriteBatch { entries, .. } if entries.len() == 1 => Some(entries[0].file),
            _ => None,
        }
    }

    fn is_file_mutation(&self) -> bool {
        self.file_mutation_target().is_some() || matches!(self, Self::WriteBatch { .. })
    }

    fn read_file_target(&self) -> Option<FileId> {
        match self {
            Self::Read { file, .. }
            | Self::Metadata(file)
            | Self::DirectoryPath(file)
            | Self::ReadDirectory { file, .. }
            | Self::BatchStatInodes { file, .. } => Some(*file),
            Self::OpenRelativeChecked { parent, .. }
            | Self::OpenRelative { parent, .. }
            | Self::RelativeMetadataChecked { parent, .. }
            | Self::RelativeMetadata { parent, .. } => Some(*parent),
            Self::ReadLinkChecked { directory, .. } | Self::ReadLink { directory, .. } => {
                Some(*directory)
            }
            _ => None,
        }
    }

    // Bound retained capacities, not only lengths. Result storage is reserved
    // until the client takes completion; the session working set is separate.
    pub(crate) fn charge(&self) -> Result<usize, Error> {
        let string = |s: &String, max| if s.len() <= max { Ok(s.capacity()) } else { Err(Error::Unsupported) };
        let pair = |a: &String, b: &String| string(a,255)?.checked_add(string(b,255)?).ok_or(Error::Io(aluminos_block::Error::Resources));
        let amount = match self {
            Self::OpenRelativeChecked{path,..}|Self::OpenChecked{path,..}|Self::Open{path,..}|Self::OpenRelative{path,..}|Self::PathMetadataChecked{path,..}|Self::RelativeMetadataChecked{path,..}|Self::PathMetadata{path,..}|Self::RelativeMetadata{path,..} => string(path,4096)?,
            Self::Read{offset,length,..} => { if *length>crate::MAX_READ_BYTES{return Err(Error::Unsupported)} crate::file::read_capacity(*offset,*length) },
            Self::DirectoryPath(..) => 4096+2048*4,
            Self::ReadDirectory{..} => 32*(core::mem::size_of::<crate::DirectoryEntry>()+255),
            Self::BatchStatInodes{inodes,..} => {
                if inodes.len()>crate::MAX_BATCH_STAT_INODES{return Err(Error::Unsupported)}
                inodes.capacity()
                    .checked_mul(core::mem::size_of::<u32>())
                    .and_then(|a| a.checked_add(inodes.len().checked_mul(core::mem::size_of::<crate::Metadata>())?))
                    .ok_or(Error::Io(aluminos_block::Error::Resources))?
            }
            Self::ReadLinkChecked{name,..}|Self::ReadLink{name,..} => string(name,255)?.checked_add(4095).ok_or(Error::Io(aluminos_block::Error::Resources))?,
            Self::OpenOrCreateChecked{name,..}|Self::CreateOpenChecked{name,..}|Self::CreateChecked{name,..}|Self::Create{name,..}|Self::CreateOpen{name,..}|Self::RemoveChecked{name,..}|Self::Remove{name,..} => string(name,255)?,
            Self::OpenOrCreatePathChecked{parent,name,..}|Self::CreatePathChecked{parent,name,..}|Self::RemovePathChecked{parent,name,..} => {
                string(parent,4096)?.checked_add(string(name,255)?).ok_or(Error::Io(aluminos_block::Error::Resources))?
            }
            Self::Symlink{name,target,..} => {
                if target.len()>4095{return Err(Error::Unsupported)}
                string(name,255)?.checked_add(target.capacity()).ok_or(Error::Io(aluminos_block::Error::Resources))?
            },
            Self::Write{bytes,..} => {if bytes.len()>crate::MAX_WRITE_BYTES{return Err(Error::Unsupported)} bytes.capacity()},
            Self::WriteBatch{entries,..} => {
                if entries.is_empty()||entries.len()>crate::MAX_GROUP_INODES{return Err(Error::Unsupported)}
                let mut total_len=0usize;let mut total_cap=0usize;
                for entry in entries {
                    if entry.runs.is_empty(){return Err(Error::Unsupported)}
                    for run in &entry.runs {
                        total_len=total_len.checked_add(run.bytes.len()).ok_or(Error::Unsupported)?;
                        if total_len>crate::MAX_WRITE_BYTES{return Err(Error::Unsupported)}
                        total_cap=total_cap.checked_add(run.bytes.capacity()).ok_or(Error::Io(aluminos_block::Error::Resources))?;
                    }
                }
                total_cap
            },
            Self::RenameChecked{old,new,..}|Self::RenameNoReplace{old,new,..}|Self::Link{old,new,..} => pair(old,new)?,
            _ => 0,
        };
        if amount>MAX_PAYLOAD_BYTES{return Err(Error::Io(aluminos_block::Error::Resources))}Ok(amount)
    }
}
struct PendingRename {source:FileId,old:String,destination:FileId,new:String,seconds:u64,nanos:u32,access:crate::OpenAccess,sticky:[Option<u32>;2],destination_lookup:bool}
impl PendingRename {
    fn authorize(&self,stat:crate::Metadata)->Result<(),Error>{
        let owner=self.sticky[usize::from(self.destination_lookup)];
        if owner.is_some_and(|uid|self.access.uid!=uid&&self.access.uid!=stat.uid){Err(Error::Denied)}else{Ok(())}
    }
}
struct PendingRemove {directory:FileId,name:String,directory_entry:bool,seconds:u64,nanos:u32,sticky_owner:Option<u32>,uid:u32}
struct PendingExclusive {directory:FileId,name:String,options:CreateOptions,access:crate::OpenAccess}
struct PendingCreate {directory:FileId,name:String,create:Result<CreateOptions,Error>,access:crate::OpenAccess}
struct PendingCreateFallback {directory:FileId,name:String,access:crate::OpenAccess,follow:bool,create_error:Option<Error>}
enum PendingPathOp {
    OpenOrCreate { name: String, create: Result<CreateOptions,Error>, access: crate::OpenAccess, follow: bool },
    Create { name: String, options: CreateOptions, access: crate::OpenAccess },
    Remove { name: String, directory_entry: bool, seconds: u64, nanos: u32, access: crate::OpenAccess },
}
struct Queued { id: RequestId, charge: usize, request: Request }
struct Finished { id: RequestId, charge: usize, result: Result<SessionEvent,Error>, meta: ReplyMeta }
impl Finished {
    fn plain(id: RequestId, charge: usize, result: Result<SessionEvent,Error>) -> Self {
        Self { id, charge, result, meta: ReplyMeta::default() }
    }
}
struct CoalescedWrite { id: RequestId, charge: usize, file: FileId, bytes: usize, next: u64 }

/// Conflict-aware dispatcher with bounded parallel reads concurrent with at
/// most one active mutation. Uncollected results count against both limits, so
/// slow clients cannot grow a hidden completion queue.
pub struct Owner<D:BlockDevice> {
    session: WriteSession<D>,
    queued: VecDeque<Queued>,
    finished: VecDeque<Finished>,
    active: Option<(RequestId,usize)>,
    coalesced_first: Option<(FileId,usize,u64)>,
    coalesced_rest: Vec<CoalescedWrite>,
    coalesced_batch_first: Option<usize>,
    coalesced_batches: Vec<(RequestId,usize,usize)>,
    coalesce_fallback: Vec<Queued>,
    suppress_coalesce_once: bool,
    reads: Vec<(RequestId,usize)>,
    read_stats: ReadStats,
    overtake_streak: usize,
    create_open: Option<FileId>,
    create_fallback: Option<PendingCreateFallback>,
    lookup_create: Option<PendingCreate>,
    lookup_exclusive: Option<PendingExclusive>,
    missing_create: bool,
    lookup_remove: Option<PendingRemove>,
    lookup_rename: Option<PendingRename>,
    pending_path: Option<PendingPathOp>,
    owned_temp_dir: Option<FileId>,
    directory_path: Option<crate::owner_path::Path>,
    identity: u64,
    next: u64,
    payload: usize,
    internal_id: Option<RequestId>,
    failure: Option<(&'static str, Error)>,
}
impl<D:BlockDevice> Owner<D> {
    pub fn new(session: WriteSession<D>) -> Result<Self,WriteSession<D>> {
        if !session.idle(){return Err(session)}
        let Ok(identity)=NEXT_OWNER.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)) else{return Err(session)};
        Ok(Self{
            session,
            queued:VecDeque::new(),
            finished:VecDeque::new(),
            active:None,
            coalesced_first:None,
            coalesced_rest:Vec::new(),
            coalesced_batch_first:None,
            coalesced_batches:Vec::new(),
            coalesce_fallback:Vec::new(),
            suppress_coalesce_once:false,
            reads:Vec::new(),
            read_stats:ReadStats::default(),
            overtake_streak:0,
            create_open:None,
            create_fallback:None,
            lookup_create:None,
            lookup_exclusive:None,
            missing_create:false,
            lookup_remove:None,
            lookup_rename:None,
            pending_path:None,
            owned_temp_dir:None,
            directory_path:None,
            identity,
            next:1,
            payload:0,
            internal_id:None,
            failure:None,
        })
    }
    pub fn outstanding(&self)->usize {
        self.queued.len()+self.finished.len()+self.reads.len()+usize::from(self.active.is_some())+self.coalesced_rest.len()+self.coalesced_batches.len()
    }
    pub fn volume_space_bytes(&self)->(u64,u64) { self.session.volume_space_bytes() }
    pub fn reserved_payload(&self)->usize {self.payload}
    pub fn has_background_reads(&self)->bool{self.session.has_background_reads()}
    pub fn has_uncheckpointed_journal(&self)->bool{self.session.has_uncheckpointed_journal()}
    pub fn checkpoint_active(&self)->bool{self.active.is_none()&&!self.session.fg_idle()}
    pub fn has_background_work(&self)->bool{self.has_background_reads()||self.checkpoint_active()}
    pub fn begin_checkpoint(&mut self,clean:bool)->Result<bool,Error>{
        if self.failed(){return Err(Error::State)}
        if self.active.is_some()||!self.session.fg_idle(){return Ok(false)}
        if clean&&!self.reads.is_empty(){return Ok(false)}
        self.session.checkpoint_journal(clean)
    }
    pub fn failed(&self)->bool {self.failure.is_some()}
    pub fn failure(&self) -> Option<(&'static str, Error)> { self.failure }
    pub fn device(&self)->&D {self.session.device()}
    pub fn tx_flushes(&self)->u64 {self.session.tx_flushes()}
    pub fn read_stats(&self)->ReadStats{
        let (ra_issued_pages, ra_consumed_pages) = self.session.ra_stats();
        ReadStats { ra_issued_pages, ra_consumed_pages, ..self.read_stats }
    }
    /// No I/O. Failure returns the original request and allocates no ID.
    pub fn submit(&mut self,request:Request)->Result<RequestId,(Error,Request)> {
        let charge=match request.charge(){Ok(n)=>n,Err(e)=>return Err((e,request))};
        if self.failed(){return Err((Error::State,request))}
        let count=self.outstanding();
        let client_count=count.saturating_sub(usize::from(self.internal_id.is_some()));
        if self.next==0||client_count>=MAX_REQUESTS||charge>MAX_PAYLOAD_BYTES-self.payload{return Err((Error::Io(aluminos_block::Error::Resources),request))}
        if self.queued.try_reserve(1).is_err()||self.finished.try_reserve(count+1-self.finished.len()).is_err(){return Err((Error::Io(aluminos_block::Error::Resources),request))}
        let id=RequestId{owner:self.identity,sequence:self.next};self.next=self.next.checked_add(1).unwrap_or(0);
        self.queued.push_back(Queued{id,charge,request});self.payload+=charge;Ok(id)
    }
    /// Submit one owner-internal request (e.g. background writeback) using its
    /// own dedicated slot/payload headroom so it can never starve or fail
    /// `Mailbox`-admitted client requests with `Io(Resources)`.
    pub(crate) fn submit_internal(&mut self,request:Request)->Result<RequestId,(Error,Request)> {
        if let Err(e)=request.charge(){return Err((e,request))}
        if self.failed()||self.internal_id.is_some(){return Err((Error::State,request))}
        let count=self.outstanding();
        if self.next==0{return Err((Error::Io(aluminos_block::Error::Resources),request))}
        if self.queued.try_reserve(1).is_err()||self.finished.try_reserve(count+1-self.finished.len()).is_err(){return Err((Error::Io(aluminos_block::Error::Resources),request))}
        let id=RequestId{owner:self.identity,sequence:self.next};self.next=self.next.checked_add(1).unwrap_or(0);
        self.queued.push_back(Queued{id,charge:0,request});
        self.internal_id=Some(id);
        Ok(id)
    }

    fn same_target(&self, a: FileId, b: FileId) -> bool {
        if a == b {
            return true;
        }
        match (self.session.file_inode(a), self.session.file_inode(b)) {
            (Some(ia), Some(ib)) => ia == ib,
            _ => false,
        }
    }

    /// True if `candidate` (queued after `earlier`) cannot safely overtake `earlier`.
    fn conflicts(&self, earlier: &Request, candidate: &Request) -> bool {
        // Orphan reclamation is a global barrier.
        if let Request::Close(f) = earlier {
            if self.session.is_final_orphan_close(*f) {
                return true;
            }
        }
        // Namespace mutations are rare and short; keep a global barrier for
        // queued operations behind them while already-active reads continue.
        if earlier.is_namespace_mutation() {
            return true;
        }
        if let Request::WriteBatch { entries, .. } = earlier {
            if let Some(cand_file) = candidate.read_file_target() {
                return entries.iter().any(|e| self.same_target(e.file, cand_file));
            }
            if candidate.is_read_only_metadata() {
                return false;
            }
            return true;
        }
        // File-scoped mutations (Write, Truncate, Chmod, Sync, Close) block
        // reads/metadata/ops targeting the same file or inode, and block later
        // mutations (mutations never overtake each other).
        if let Some(mut_file) = earlier.file_mutation_target() {
            if let Some(cand_file) = candidate.read_file_target() {
                return self.same_target(mut_file, cand_file);
            }
            if candidate.is_read_only_metadata() {
                // Path-based Open/Stat does not target a known FileId yet,
                // so unrelated path lookups may overtake a file-scoped write/sync.
                return false;
            }
            return true;
        }
        // `earlier` is read-only (Read or read-only metadata): read-only ops
        // never conflict with each other; mutations never overtake earlier ops.
        !(matches!(candidate, Request::Read { .. }) || candidate.is_read_only_metadata())
    }

    fn read_allowed_against_active(&self, file: FileId) -> bool {
        let active = self.session.active_conflict();
        match active {
            ActiveConflict::All | ActiveConflict::Namespace => false,
            ActiveConflict::None | ActiveConflict::JournalFlush => true,
            ActiveConflict::Inode(_) | ActiveConflict::Inodes(_, _) => {
                self.session.file_inode(file).is_none_or(|ino| !active.blocks_inode(ino))
            }
        }
    }

    fn find_admittable_read(&self) -> Option<usize> {
        if self.reads.len() >= crate::MAX_PARALLEL_READS {
            return None;
        }
        for (pos, q) in self.queued.iter().enumerate() {
            let Request::Read { file, .. } = q.request else {
                continue;
            };
            if !self.read_allowed_against_active(file) {
                continue;
            }
            if self.queued.iter().take(pos).any(|earlier| self.conflicts(&earlier.request, &q.request)) {
                continue;
            }
            return Some(pos);
        }
        None
    }

    fn can_start_foreground(&self, request: &Request) -> bool {
        if let Request::Read { .. } = request {
            return false;
        }
        if let Request::Close(file) = request {
            if self.session.demand_read_on_file(*file) {
                return false;
            }
            if let Some(ino) = self.session.file_inode(*file) {
                if self.session.demand_read_on_inode(ino) {
                    return false;
                }
            }
            if self.session.is_final_orphan_close(*file) && self.session.has_demand_reads() {
                return false;
            }
            return true;
        }
        if let Request::WriteBatch { entries, .. } = request {
            for entry in entries {
                if let Some(ino) = self.session.file_inode(entry.file) {
                    if self.session.demand_read_on_inode(ino) {
                        return false;
                    }
                }
            }
            return true;
        }
        if let Some(mut_file) = request.file_mutation_target() {
            // File-scoped Write/Truncate/Chmod/Sync waits if a demand read lane
            // is currently active on the same inode.
            if let Some(ino) = self.session.file_inode(mut_file) {
                if self.session.demand_read_on_inode(ino) {
                    return false;
                }
            }
            return true;
        }
        true
    }

    fn find_admittable_foreground(&self) -> Option<usize> {
        if self.active.is_some() || !self.session.fg_idle() || self.queued.is_empty() {
            return None;
        }
        // Prefer queue head when runnable (unless overtake is needed because
        // head is blocked on an active read or is a mutation and a non-conflicting
        // read-only metadata op can overtake within the starvation budget).
        let head = &self.queued[0].request;
        let head_is_mutation = head.is_file_mutation() || head.is_namespace_mutation();
        let head_runnable = self.can_start_foreground(head);

        if !head_is_mutation && head_runnable {
            return Some(0);
        }

        // If head is a queued mutation (or blocked), allow a non-conflicting
        // read-only metadata op to overtake up to MAX_CONSECUTIVE_OVERTAKES
        // times (or unbounded while head itself is blocked on an active read).
        if !head_runnable || self.overtake_streak < MAX_CONSECUTIVE_OVERTAKES {
            for (pos, q) in self.queued.iter().enumerate().skip(1) {
                if !q.request.is_read_only_metadata() {
                    continue;
                }
                if !self.can_start_foreground(&q.request) {
                    continue;
                }
                if self.queued.iter().take(pos).any(|earlier| self.conflicts(&earlier.request, &q.request)) {
                    continue;
                }
                return Some(pos);
            }
        }

        if head_runnable {
            Some(0)
        } else {
            None
        }
    }

    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if !self.finished.is_empty(){return Ok(crate::ProgressState::Ready)}
        if self.failed(){return Err(Error::State)}
        if self.find_admittable_read().is_some() || self.find_admittable_foreground().is_some() {
            return Ok(crate::ProgressState::Ready);
        }
        self.session.prepare_progress()
    }
    /// Activate hardware interrupts on the underlying block device while idle.
    pub fn activate_interrupts(&mut self)->Result<(),Error>{
        if self.failed() || self.active.is_some() || !self.reads.is_empty() || !self.queued.is_empty() {
            return Err(Error::State);
        }
        self.session.activate_interrupts()
    }
    /// Arm pending waits without consuming completions.
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if self.failed(){return Err(Error::State)}
        if !self.finished.is_empty()
            || self.find_admittable_read().is_some()
            || self.find_admittable_foreground().is_some()
        {
            return Ok(true);
        }
        self.session.prepare_read_wait()
    }

    fn poison_all(&mut self, err: Error) {
        self.session.abort_journal();
        self.failure.get_or_insert(("device or read lanes", err));
        self.coalesced_first = None;
        self.coalesce_fallback.clear();
        if let Some((id, charge)) = self.active.take() {
            self.complete(id, charge, Err(err));
        }
        for w in self.coalesced_rest.drain(..) {
            self.finished.push_back(Finished::plain(w.id, w.charge, Err(err)));
        }
        for (id, charge) in self.reads.drain(..) {
            self.finished.push_back(Finished::plain(id, charge, Err(err)));
        }
    }

    fn admit_reads(&mut self) -> bool {
        let mut produced_error = false;
        while let Some(pos) = self.find_admittable_read() {
            let (id, charge, file, offset, length) = {
                let q = &self.queued[pos];
                let Request::Read { file, offset, length } = q.request else { unreachable!() };
                (q.id, q.charge, file, offset, length)
            };
            if self.reads.try_reserve(1).is_err() {
                self.queued.remove(pos);
                self.finished.push_back(Finished::plain(
                    id,
                    charge,
                    Err(Error::Io(aluminos_block::Error::Resources)),
                ));
                produced_error = true;
                break;
            }
            match self.session.begin_read_lane(id.sequence, file, offset, length) {
                Ok(()) => {
                    self.queued.remove(pos);
                    self.reads.push((id, charge));
                    self.read_stats.started = self.read_stats.started.saturating_add(1);
                    self.read_stats.peak_active = self.read_stats.peak_active.max(self.reads.len());
                }
                Err(Error::Io(aluminos_block::Error::Busy)) => break,
                Err(e) => {
                    self.queued.remove(pos);
                    self.finished.push_back(Finished::plain(id, charge, Err(e)));
                    produced_error = true;
                    break;
                }
            }
        }
        // Count queued reads that remain blocked behind a real conflict.
        if self.reads.len() < crate::MAX_PARALLEL_READS
            && self.queued.iter().any(|q| matches!(q.request, Request::Read { .. }))
        {
            self.read_stats.barrier_waits = self.read_stats.barrier_waits.saturating_add(1);
        }
        produced_error
    }

    fn advance_foreground(&mut self) -> bool {
        let Some((id, charge)) = self.active.take() else {
            return false;
        };
        let phase = self.session.foreground_phase();
        let reply = self.session.poll_foreground();
        if let Err(error) = reply.as_ref() && !self.session.fg_idle() {
            self.failure.get_or_insert((phase, *error));
        }
        match reply {
            Ok(None) => {
                self.active = Some((id, charge));
                false
            }
            Ok(Some(event)) => {
                if let Some(mut path) = self.directory_path.take() {
                    match path.advance(&mut self.session, event) {
                        Ok(None) => {
                            self.directory_path = Some(path);
                            self.active = Some((id, charge));
                            return false;
                        }
                        result => {
                            let cleanup = path.release(&mut self.session);
                            if let Err(error) = cleanup {
                                self.failure.get_or_insert(("directory release", error));
                            }
                            let result = result
                                .and_then(|bytes| bytes.ok_or(Error::State))
                                .and_then(|bytes| cleanup.map(|()| SessionEvent::Path(bytes)));
                            self.complete(id, charge, result);
                            return true;
                        }
                    }
                }
                if let Some(mut pending) = self.lookup_rename.take() {
                    let result = match event {
                        SessionEvent::Metadata(stat) => pending.authorize(stat).and_then(|()| {
                            if pending.destination_lookup {
                                self.begin_rename(pending)
                            } else {
                                self.session.relative_metadata_checked(
                                    pending.destination,
                                    &pending.new,
                                    false,
                                    pending.access,
                                )?;
                                pending.destination_lookup = true;
                                self.lookup_rename = Some(pending);
                                Ok(())
                            }
                        }),
                        _ => Err(Error::Corrupt),
                    };
                    match result {
                        Ok(()) => {
                            self.active = Some((id, charge));
                            return false;
                        }
                        Err(error) => {
                            self.complete(id, charge, Err(error));
                            return true;
                        }
                    }
                }
                if let Some(pending_path) = self.pending_path.take() {
                    let result = match event {
                        SessionEvent::Opened(dir_id, parent_stat) => {
                            self.owned_temp_dir = Some(dir_id);
                            match pending_path {
                                PendingPathOp::OpenOrCreate { name, create, access, follow } => {
                                    self.begin_open_or_create(dir_id, name, create, access, follow)
                                }
                                PendingPathOp::Create { name, options, access } => {
                                    self.session.relative_metadata_checked(dir_id, &name, false, crate::OpenAccess { requested: 0, ..access })
                                        .map(|()| {
                                            self.lookup_exclusive = Some(PendingExclusive { directory: dir_id, name, options, access });
                                        })
                                }
                                PendingPathOp::Remove { name, directory_entry, seconds, nanos, access } => {
                                    self.session.authorize_directory(dir_id, crate::OpenAccess { requested: 3, ..access })
                                        .and_then(|()| {
                                            if parent_stat.mode & 0o1000 != 0 {
                                                self.session.relative_metadata_checked(dir_id, &name, false, access).map(|()| {
                                                    self.lookup_remove = Some(PendingRemove {
                                                        directory: dir_id,
                                                        name,
                                                        directory_entry,
                                                        seconds,
                                                        nanos,
                                                        sticky_owner: Some(parent_stat.uid),
                                                        uid: access.uid,
                                                    });
                                                })
                                            } else if directory_entry {
                                                self.session.rmdir(dir_id, &name, seconds, nanos)
                                            } else {
                                                self.session.unlink(dir_id, &name, seconds, nanos)
                                            }
                                        })
                                }
                            }
                        }
                        _ => Err(Error::Corrupt),
                    };
                    match result {
                        Ok(()) => {
                            self.active = Some((id, charge));
                            return false;
                        }
                        Err(error) => {
                            self.complete(id, charge, Err(error));
                            return true;
                        }
                    }
                }
                if let Some(pending) = self.lookup_remove.take() {
                    let result = match event {
                        SessionEvent::Metadata(stat) => {
                            if pending.sticky_owner.is_some_and(|owner| pending.uid != owner && pending.uid != stat.uid) {
                                Err(Error::Denied)
                            } else if pending.directory_entry {
                                self.session.rmdir(pending.directory, &pending.name, pending.seconds, pending.nanos)
                            } else {
                                self.session.unlink(pending.directory, &pending.name, pending.seconds, pending.nanos)
                            }
                        }
                        _ => Err(Error::Corrupt),
                    };
                    match result {
                        Ok(()) => {
                            self.active = Some((id, charge));
                            return false;
                        }
                        Err(error) => {
                            self.complete(id, charge, Err(error));
                            return true;
                        }
                    }
                }
                if self.lookup_exclusive.is_some() {
                    let result = if matches!(event, SessionEvent::Metadata(_)) {
                        Err(Error::Exists)
                    } else {
                        Err(Error::Corrupt)
                    };
                    self.complete(id, charge, result);
                    return true;
                }
                if let Some(parent) = self.create_open.take() {
                    self.create_fallback = None;
                    match event {
                        SessionEvent::Created { directory, inode } if directory == parent => {
                            match self.session.open_inode(inode) {
                                Ok(()) => {
                                    self.active = Some((id, charge));
                                    return false;
                                }
                                Err(error) => {
                                    self.complete(id, charge, Err(error));
                                    return true;
                                }
                            }
                        }
                        _ => {
                            self.failure.get_or_insert(("unexpected reply", Error::Corrupt));
                            self.complete(id, charge, Err(Error::Corrupt));
                            return true;
                        }
                    }
                }
                if let Some((file, bytes, next)) = self.coalesced_first.take() {
                    self.coalesce_fallback.clear();
                    if matches!(event, SessionEvent::WrittenBatch { .. }) {
                        self.complete(id, charge, Ok(SessionEvent::Written { file, bytes, next }));
                        for w in self.coalesced_rest.drain(..) {
                            self.finished.push_back(Finished::plain(
                                w.id,
                                w.charge,
                                Ok(SessionEvent::Written {
                                    file: w.file,
                                    bytes: w.bytes,
                                    next: w.next,
                                }),
                            ));
                        }
                    } else {
                        self.failure.get_or_insert(("unexpected reply", Error::Corrupt));
                        self.complete(id, charge, Err(Error::Corrupt));
                        for w in self.coalesced_rest.drain(..) {
                            self.finished.push_back(Finished::plain(w.id, w.charge, Err(Error::Corrupt)));
                        }
                    }
                    return true;
                }
                if let Some(first_bytes) = self.coalesced_batch_first.take() {
                    if matches!(event, SessionEvent::WrittenBatch { .. }) {
                        self.complete(id, charge, Ok(SessionEvent::WrittenBatch { bytes: first_bytes }));
                        for (rid, rcharge, rbytes) in self.coalesced_batches.drain(..) {
                            self.finished.push_back(Finished::plain(
                                rid,
                                rcharge,
                                Ok(SessionEvent::WrittenBatch { bytes: rbytes }),
                            ));
                        }
                    } else {
                        self.failure.get_or_insert(("unexpected reply", Error::Corrupt));
                        self.complete(id, charge, Err(Error::Corrupt));
                        for (rid, rcharge, _) in self.coalesced_batches.drain(..) {
                            self.finished.push_back(Finished::plain(rid, rcharge, Err(Error::Corrupt)));
                        }
                    }
                    return true;
                }
                self.complete(id, charge, Ok(event));
                true
            }
            Err(Error::NotFound) if self.lookup_rename.as_ref().is_some_and(|p| p.destination_lookup) => {
                let pending = self.lookup_rename.take().unwrap();
                match self.begin_rename(pending) {
                    Ok(()) => {
                        self.active = Some((id, charge));
                        false
                    }
                    Err(error) => {
                        self.complete(id, charge, Err(error));
                        true
                    }
                }
            }
            Err(Error::NotFound) if self.lookup_exclusive.is_some() => {
                let pending = self.lookup_exclusive.take().unwrap();
                let result = Self::creation_options(&self.session, pending.directory, pending.options, pending.access)
                    .and_then(|options| self.session.create(pending.directory, &pending.name, options));
                match result {
                    Ok(()) => {
                        self.active = Some((id, charge));
                        false
                    }
                    Err(error) => {
                        self.complete(id, charge, Err(error));
                        true
                    }
                }
            }
            Err(Error::NotFound) if self.lookup_create.is_some() => {
                let pending = self.lookup_create.take().unwrap();
                match self.begin_missing_create(pending) {
                    Ok(()) => {
                        self.active = Some((id, charge));
                        false
                    }
                    Err(error) => {
                        self.complete(id, charge, Err(error));
                        true
                    }
                }
            }
            Err(error) if self.create_open.is_some() && self.create_fallback.is_some() && self.session.fg_idle() => {
                self.create_open = None;
                let mut fb = self.create_fallback.take().unwrap();
                fb.create_error = Some(error);
                match self.session.open_relative_checked(
                    fb.directory,
                    &fb.name,
                    crate::OpenKind::Any,
                    fb.follow,
                    fb.access,
                ) {
                    Ok(()) => {
                        self.create_fallback = Some(fb);
                        self.active = Some((id, charge));
                        false
                    }
                    Err(e) => {
                        self.complete(id, charge, Err(e));
                        true
                    }
                }
            }
            Err(Error::NotFound) if self.create_open.is_none() && self.create_fallback.as_ref().is_some_and(|fb| fb.create_error.is_some()) => {
                let fb = self.create_fallback.take().unwrap();
                let err = match fb.create_error.unwrap_or(Error::NotFound) {
                    Error::Exists => Error::Unsupported,
                    other => other,
                };
                self.complete(id, charge, Err(err));
                true
            }
            Err(error) => {
                if self.coalesced_first.take().is_some() {
                    if self.session.fg_idle() && !self.failed() && !self.coalesce_fallback.is_empty() {
                        self.coalesced_rest.clear();
                        let fallback = core::mem::take(&mut self.coalesce_fallback);
                        for item in fallback.into_iter().rev() {
                            self.queued.push_front(item);
                        }
                        self.suppress_coalesce_once = true;
                        return false;
                    }
                    self.coalesce_fallback.clear();
                    self.complete(id, charge, Err(error));
                    for w in self.coalesced_rest.drain(..) {
                        self.finished.push_back(Finished::plain(w.id, w.charge, Err(error)));
                    }
                    return true;
                }
                if self.coalesced_batch_first.take().is_some() {
                    self.complete(id, charge, Err(error));
                    for (rid, rcharge, _) in self.coalesced_batches.drain(..) {
                        self.finished.push_back(Finished::plain(rid, rcharge, Err(error)));
                    }
                    return true;
                }
                let error = if self.missing_create && error == Error::Exists {
                    Error::Unsupported
                } else {
                    error
                };
                self.complete(id, charge, Err(error));
                true
            }
        }
    }

    fn advance_reads(&mut self) -> bool {
        if self.reads.is_empty() && !self.has_background_reads() {
            return false;
        }
        match self.session.advance_read_lanes() {
            Ok(None) => false,
            Ok(Some((token, bytes))) => {
                let index = self
                    .reads
                    .iter()
                    .position(|(id, _)| id.sequence == token)
                    .expect("owned read lane");
                let (id, charge) = self.reads.remove(index);
                self.finished.push_back(Finished::plain(
                    id,
                    charge,
                    Ok(SessionEvent::Read(bytes)),
                ));
                true
            }
            Err(e) => {
                self.poison_all(e);
                true
            }
        }
    }

    fn try_start_coalesced_writes(&mut self) -> Option<bool> {
        if self.suppress_coalesce_once || self.queued.len() < 2 || self.session.has_pending_tx() {
            return None;
        }
        if !matches!(self.queued[0].request, Request::Write { .. }) {
            return None;
        }
        let max_file_size = u64::from(u32::MAX) * 4096;
        let mut inode_sizes: Vec<(u32, u64)> = Vec::new();
        let mut plans: Vec<(u64, u64)> = Vec::new();
        let mut total_bytes = 0usize;
        let mut max_ts = (0u64, 0u32);
        for q in &self.queued {
            let Request::Write { file, offset, bytes, seconds, nanos } = &q.request else {
                break;
            };
            let Some(ino) = self.session.file_inode(*file) else {
                break;
            };
            if self.session.kind(*file) != Ok(crate::FileKind::Regular)
                || self.session.demand_read_on_inode(ino)
                || bytes.is_empty()
                || *seconds > 0x7fffffff
                || *nanos >= 1_000_000_000
            {
                break;
            }
            let size_idx = if let Some(p) = inode_sizes.iter().position(|(n, _)| *n == ino) {
                p
            } else {
                if inode_sizes.len() >= crate::MAX_GROUP_INODES {
                    break;
                }
                let Ok(len) = self.session.len(*file) else {
                    break;
                };
                if inode_sizes.try_reserve(1).is_err() {
                    break;
                }
                inode_sizes.push((ino, len));
                inode_sizes.len() - 1
            };
            let cur_size = inode_sizes[size_idx].1;
            let start = offset.unwrap_or(cur_size);
            let Some(end) = start.checked_add(bytes.len() as u64) else {
                break;
            };
            if end > max_file_size {
                break;
            }
            let Some(new_total) = total_bytes.checked_add(bytes.len()) else {
                break;
            };
            if new_total > crate::MAX_WRITE_BYTES {
                break;
            }
            if plans.try_reserve(1).is_err() {
                break;
            }
            total_bytes = new_total;
            inode_sizes[size_idx].1 = cur_size.max(end);
            if (*seconds, *nanos) > max_ts {
                max_ts = (*seconds, *nanos);
            }
            plans.push((start, end));
        }
        if plans.len() < 2 {
            return None;
        }
        let count = plans.len();
        let mut entries: Vec<WriteBatchEntry> = Vec::new();
        let mut meta: Vec<CoalescedWrite> = Vec::new();
        if entries.try_reserve_exact(count).is_err() || meta.try_reserve_exact(count).is_err() {
            return None;
        }
        let mut fallback = Vec::new();
        let mut keep_fallback = total_bytes <= 256 * 1024 && fallback.try_reserve_exact(count).is_ok();
        for (start, end) in plans {
            let q = self.queued.pop_front().unwrap();
            let Request::Write { file, offset, bytes, seconds, nanos } = q.request else {
                unreachable!()
            };
            let len = bytes.len();
            if keep_fallback {
                let mut copy = Vec::new();
                if copy.try_reserve_exact(len).is_ok() {
                    copy.extend_from_slice(&bytes);
                    fallback.push(Queued {
                        id: q.id,
                        charge: q.charge,
                        request: Request::Write { file, offset, bytes: copy, seconds, nanos },
                    });
                } else {
                    fallback.clear();
                    keep_fallback = false;
                }
            }
            let mut runs = Vec::new();
            if runs.try_reserve_exact(1).is_err() {
                // Restore popped items cleanly if OOM during setup.
                if keep_fallback {
                    for item in fallback.into_iter().rev() {
                        self.queued.push_front(item);
                    }
                    return None;
                }
                self.queued.push_front(Queued {
                    id: q.id,
                    charge: q.charge,
                    request: Request::Write { file, offset, bytes, seconds, nanos },
                });
                for (m, e) in meta.into_iter().zip(entries.into_iter()).rev() {
                    let run = e.runs.into_iter().next().unwrap();
                    let bytes = match run.bytes {
                        WriteBytes::Owned(v) => v,
                        WriteBytes::Shared(arc) => arc.as_ref().clone(),
                        WriteBytes::Buffer(rb) => rb.as_ref().to_vec(),
                    };
                    self.queued.push_front(Queued {
                        id: m.id,
                        charge: m.charge,
                        request: Request::Write {
                            file: m.file,
                            offset: Some(run.offset),
                            bytes,
                            seconds: max_ts.0,
                            nanos: max_ts.1,
                        },
                    });
                }
                return None;
            }
            runs.push(WriteRun { offset: start, bytes: WriteBytes::Owned(bytes) });
            entries.push(WriteBatchEntry { file, runs, min_size: None });
            meta.push(CoalescedWrite {
                id: q.id,
                charge: q.charge,
                file,
                bytes: len,
                next: end,
            });
        }
        match self.session.write_batch(entries, max_ts.0, max_ts.1) {
            Ok(()) => {
                let first = meta.remove(0);
                self.overtake_streak = 0;
                self.active = Some((first.id, first.charge));
                self.coalesced_first = Some((first.file, first.bytes, first.next));
                self.coalesced_rest = meta;
                self.coalesce_fallback = fallback;
                Some(false)
            }
            Err(error) => {
                if !fallback.is_empty() && self.session.fg_idle() && !self.failed() {
                    for item in fallback.into_iter().rev() {
                        self.queued.push_front(item);
                    }
                    self.suppress_coalesce_once = true;
                    return None;
                }
                let first = meta.remove(0);
                self.complete(first.id, first.charge, Err(error));
                for w in meta {
                    self.finished.push_back(Finished::plain(w.id, w.charge, Err(error)));
                }
                Some(true)
            }
        }
    }

    fn try_start_coalesced_write_batches(&mut self) -> Option<bool> {
        if self.suppress_coalesce_once || self.queued.len() < 2 {
            return None;
        }
        if !matches!(self.queued[0].request, Request::WriteBatch { .. }) {
            return None;
        }
        let mut distinct_inodes: Vec<u32> = Vec::new();
        let mut batch_bytes_list: Vec<usize> = Vec::new();
        let mut total_bytes = 0usize;
        let mut total_entries = 0usize;
        let mut max_ts = (0u64, 0u32);
        for q in &self.queued {
            let Request::WriteBatch { entries, seconds, nanos } = &q.request else {
                break;
            };
            if entries.is_empty()
                || entries.len() > crate::MAX_GROUP_INODES
                || *seconds > 0x7fffffff
                || *nanos >= 1_000_000_000
            {
                break;
            }
            let mut batch_bytes = 0usize;
            let mut ok = true;
            let prev_ino_len = distinct_inodes.len();
            for entry in entries {
                let Some(ino) = self.session.file_inode(entry.file) else {
                    ok = false;
                    break;
                };
                if self.session.kind(entry.file) != Ok(crate::FileKind::Regular)
                    || self.session.demand_read_on_inode(ino)
                    || entry.runs.is_empty()
                {
                    ok = false;
                    break;
                }
                if !distinct_inodes.contains(&ino) {
                    if distinct_inodes.len() >= crate::MAX_GROUP_INODES
                        || distinct_inodes.try_reserve(1).is_err()
                    {
                        ok = false;
                        break;
                    }
                    distinct_inodes.push(ino);
                }
                for run in &entry.runs {
                    if run.bytes.is_empty() {
                        ok = false;
                        break;
                    }
                    let Some(nb) = batch_bytes.checked_add(run.bytes.len()) else {
                        ok = false;
                        break;
                    };
                    batch_bytes = nb;
                }
                if !ok {
                    break;
                }
            }
            if !ok || batch_bytes == 0 {
                distinct_inodes.truncate(prev_ino_len);
                break;
            }
            let Some(new_total) = total_bytes.checked_add(batch_bytes) else {
                distinct_inodes.truncate(prev_ino_len);
                break;
            };
            if new_total > crate::MAX_WRITE_BYTES
                || batch_bytes_list.try_reserve(1).is_err()
            {
                distinct_inodes.truncate(prev_ino_len);
                break;
            }
            total_bytes = new_total;
            total_entries += entries.len();
            if (*seconds, *nanos) > max_ts {
                max_ts = (*seconds, *nanos);
            }
            batch_bytes_list.push(batch_bytes);
        }
        if batch_bytes_list.len() < 2 {
            return None;
        }
        let mut merged_entries = Vec::new();
        let mut meta: Vec<(RequestId, usize, usize)> = Vec::new();
        if merged_entries.try_reserve_exact(total_entries).is_err()
            || meta.try_reserve_exact(batch_bytes_list.len()).is_err()
        {
            return None;
        }
        for bbytes in batch_bytes_list {
            let q = self.queued.pop_front().unwrap();
            let Request::WriteBatch { entries, .. } = q.request else {
                unreachable!()
            };
            merged_entries.extend(entries);
            meta.push((q.id, q.charge, bbytes));
        }
        match self.session.write_batch(merged_entries, max_ts.0, max_ts.1) {
            Ok(()) => {
                let (first_id, first_charge, first_bytes) = meta.remove(0);
                self.overtake_streak = 0;
                self.active = Some((first_id, first_charge));
                self.coalesced_batch_first = Some(first_bytes);
                self.coalesced_batches = meta;
                Some(false)
            }
            Err(error) => {
                let (first_id, first_charge, _) = meta.remove(0);
                self.complete(first_id, first_charge, Err(error));
                for (rid, rcharge, _) in meta {
                    self.finished.push_back(Finished::plain(rid, rcharge, Err(error)));
                }
                Some(true)
            }
        }
    }

    /// Admit non-conflicting reads and at most one foreground op, pump the
    /// shared device mux at most once, and publish any completed event.
    pub fn poll(&mut self)->bool {
        if self.failed() {
            if let Some(Queued { id, charge, .. }) = self.queued.pop_front() {
                self.complete(id, charge, Err(Error::State));
                return true;
            }
            return false;
        }

        // 1. Admit non-conflicting Demand reads even while a foreground mutation is active!
        if self.admit_reads() {
            return true;
        }

        // If the head request is a queued mutation/close waiting on active
        // demand reads for its inode, drop unsent background readahead for
        // that inode so it does not compete with draining demand reads.
        if !self.reads.is_empty() {
            if let Some(front) = self.queued.front() {
                if let Request::WriteBatch { entries, .. } = &front.request {
                    for entry in entries {
                        if let Some(ino) = self.session.file_inode(entry.file) {
                            self.session.cancel_background_reads_for_inode(ino);
                        }
                    }
                } else if let Some(target) = front.request.file_mutation_target() {
                    if let Some(ino) = self.session.file_inode(target) {
                        self.session.cancel_background_reads_for_inode(ino);
                    }
                }
            }
        }

        // 2. Admit one foreground op if the foreground slot is idle.
        if let Some(pos) = self.find_admittable_foreground() {
            if self.session.needs_tx_flush_for(&self.queued[pos].request) {
                if let Err(e) = self.session.begin_tx_flush() {
                    self.poison_all(e);
                    return true;
                }
            } else if pos == 0 {
                if let Some(done) = self
                    .try_start_coalesced_writes()
                    .or_else(|| self.try_start_coalesced_write_batches())
                {
                    if done {
                        return true;
                    }
                } else {
                    self.suppress_coalesce_once = false;
                    let Queued { id, charge, request } = self.queued.remove(0).unwrap();
                    self.overtake_streak = 0;
                    match self.start(request) {
                        Ok(None) => {
                            self.active = Some((id, charge));
                        }
                        Ok(Some(event)) => {
                            self.complete(id, charge, Ok(event));
                            return true;
                        }
                        Err(error) => {
                            self.complete(id, charge, Err(error));
                            return true;
                        }
                    }
                }
            } else {
                let Queued { id, charge, request } = self.queued.remove(pos).unwrap();
                self.overtake_streak = self.overtake_streak.saturating_add(1);
                match self.start(request) {
                    Ok(None) => {
                        self.active = Some((id, charge));
                    }
                    Ok(Some(event)) => {
                        self.complete(id, charge, Ok(event));
                        return true;
                    }
                    Err(error) => {
                        self.complete(id, charge, Err(error));
                        return true;
                    }
                }
            }
        }

        // 3. Advance read lanes & foreground state machines to populate outboxes
        //    or consume already-delivered completions.
        if self.advance_reads() {
            return true;
        }
        if self.advance_foreground() {
            return true;
        }
        if self.active.is_none() && !self.session.fg_idle() {
            if let Err(e) = self.session.poll_foreground() {
                self.poison_all(e);
                return true;
            }
        }

        // 4. Pump the underlying device mux at most once per poll().
        if self.active.is_some() || !self.session.fg_idle() || !self.reads.is_empty() || self.has_background_reads() {
            match self.session.mux_pump() {
                Ok(PumpResult::Lane) => {
                    if self.advance_reads() {
                        return true;
                    }
                }
                Ok(PumpResult::Foreground) => {
                    if self.advance_foreground() {
                        return true;
                    }
                    if self.active.is_none() && !self.session.fg_idle() {
                        if let Err(e) = self.session.poll_foreground() {
                            self.poison_all(e);
                            return true;
                        }
                    }
                }
                Ok(PumpResult::None) => {}
                Err(e) => {
                    self.poison_all(e);
                    return true;
                }
            }
        }
        false
    }

    fn complete(&mut self,id:RequestId,charge:usize,result:Result<SessionEvent,Error>){
        let meta = self.session.last_reply_meta();
        if let Some(path)=self.directory_path.take(){if let Err(e)=path.release(&mut self.session){self.failure.get_or_insert(("release path",e));}}
        if let Some(dir_id)=self.owned_temp_dir.take(){if let Err(e)=self.session.close(dir_id){self.failure.get_or_insert(("close directory",e));}}
        self.pending_path=None;self.create_open=None;self.create_fallback=None;self.lookup_create=None;self.lookup_exclusive=None;self.missing_create=false;self.lookup_remove=None;self.lookup_rename=None;
        if !self.session.fg_idle() {
            self.failure.get_or_insert((self.session.foreground_phase(), result.as_ref().err().copied().unwrap_or(Error::State)));
        }
        self.finished.push_back(Finished{id,charge,result,meta});
    }
    pub fn take(&mut self)->Option<(RequestId,Result<SessionEvent,Error>)>{
        self.take_with_meta().map(|(id, result, _)| (id, result))
    }
    pub fn take_with_meta(&mut self)->Option<(RequestId,Result<SessionEvent,Error>,ReplyMeta)>{
        self.finished.pop_front().map(|done|{
            self.payload-=done.charge;
            if self.internal_id == Some(done.id) {
                self.internal_id = None;
            }
            (done.id,done.result,done.meta)
        })
    }
    /// No accepted request/result may be abandoned to extract the device owner.
    pub fn into_session(self)->Result<WriteSession<D>,Self>{
        if self.outstanding()!=0||self.failed()||!self.session.idle(){return Err(self)}Ok(self.session)
    }
    fn begin_rename(&mut self,pending:PendingRename)->Result<(),Error>{
        self.session.rename_to(pending.source,&pending.old,pending.destination,&pending.new,pending.seconds,pending.nanos)
    }
    fn creation_options(session:&WriteSession<D>,directory:FileId,mut options:CreateOptions,access:crate::OpenAccess)->Result<CreateOptions,Error>{
        if options.uid!=access.uid||options.gid!=access.gid{return Err(Error::Denied)}
        session.authorize_directory(directory,crate::OpenAccess{requested:3,..access})?;
        let parent=session.metadata(directory)?;
        if parent.mode&0o2000!=0{
            options.gid=parent.gid;
            if options.mode&0xf000==0x4000{options.mode|=0o2000;}
        }
        Ok(options)
    }
    fn begin_open_or_create(
        &mut self,
        directory: FileId,
        name: String,
        create: Result<CreateOptions, Error>,
        access: crate::OpenAccess,
        follow: bool,
    ) -> Result<(), Error> {
        if let Ok(opts) = create {
            if !self.session.has_cached_child(directory, &name) {
                if let Ok(options) = Self::creation_options(&self.session, directory, opts, access) {
                    if options.mode & 0xf000 == 0x8000 && self.session.reserve_open_slot().is_ok() {
                        match self.session.create(directory, &name, options) {
                            Ok(()) => {
                                self.create_open = Some(directory);
                                self.create_fallback = Some(PendingCreateFallback {
                                    directory,
                                    name,
                                    access,
                                    follow,
                                    create_error: None,
                                });
                                return Ok(());
                            }
                            Err(_) if self.session.fg_idle() => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        }
        self.session.open_relative_checked(directory, &name, crate::OpenKind::Any, follow, access)?;
        self.lookup_create = Some(PendingCreate { directory, name, create, access });
        Ok(())
    }
    fn begin_missing_create(&mut self,pending:PendingCreate)->Result<(),Error>{
        let options=Self::creation_options(&self.session,pending.directory,pending.create?,pending.access)?;
        if options.mode&0xf000!=0x8000{return Err(Error::Unsupported)}
        self.session.reserve_open_slot()?;self.session.create(pending.directory,&pending.name,options)?;
        self.create_open=Some(pending.directory);self.missing_create=true;Ok(())
    }
    fn start(&mut self,request:Request)->Result<Option<SessionEvent>,Error>{
        let s=&mut self.session;
        match request {
            Request::OpenChecked{path,kind,follow,access}=>s.open_path_checked(&path,kind,follow,access)?,
            Request::Open{path,kind,follow}=>s.open_path_options(&path,kind,follow)?,
            Request::OpenInode(number)=>s.open_inode(number)?,
            Request::OpenRelativeChecked{parent,path,kind,follow,access}=>s.open_relative_checked(parent,&path,kind,follow,access)?,
            Request::OpenRelative{parent,path,kind,follow}=>s.open_relative_options(parent,&path,kind,follow)?,
            Request::DirectoryPath(file)=>{
                let path=crate::owner_path::Path::start(s,file)?;
                if path.root(){return Ok(Some(SessionEvent::Path(alloc::vec![b'/'])))}
                self.directory_path=Some(path);
            },
            Request::Metadata(id)=>return s.metadata(id).map(|m|Some(SessionEvent::Metadata(m))),
            Request::PathMetadataChecked{path,follow,access}=>s.path_metadata_checked(&path,follow,access)?,
            Request::RelativeMetadataChecked{parent,path,follow,access}=>s.relative_metadata_checked(parent,&path,follow,access)?,
            Request::PathMetadata{path,follow}=>s.path_metadata(&path,follow)?,
            Request::RelativeMetadata{parent,path,follow}=>s.relative_metadata(parent,&path,follow)?,
            Request::Read{file,offset,length}=>s.read_at(file,offset,length)?,
            Request::ReadDirectory{file,cursor}=>s.read_directory(file,cursor)?,
            Request::BatchStatInodes{file,inodes,access}=>s.batch_stat_inodes(file,inodes,access)?,
            Request::ReadLinkChecked{directory,name,access}=>{s.authorize_directory(directory,crate::OpenAccess{requested:1,..access})?;s.readlink(directory,&name)?;},
            Request::ReadLink{directory,name}=>s.readlink(directory,&name)?,
            Request::OpenOrCreateChecked{directory,name,create,access,follow}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                self.begin_open_or_create(directory,name,create,access,follow)?;
            },
            Request::OpenOrCreatePathChecked{parent,name,create,access,follow}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                s.open_path_checked(&parent,crate::OpenKind::Directory,true,crate::OpenAccess{requested:1,..access})?;
                self.pending_path=Some(PendingPathOp::OpenOrCreate{name,create,access,follow});
            },
            Request::CreateOpenChecked{directory,name,options,access}=>{
                let options=Self::creation_options(s,directory,options,access)?;
                if options.mode&0xf000!=0x8000{return Err(Error::Unsupported)}
                s.reserve_open_slot()?;s.create(directory,&name,options)?;self.create_open=Some(directory);
            },
            Request::CreateOpen{directory,name,options}=>{
                if options.mode&0xf000!=0x8000{return Err(Error::Unsupported)}
                s.reserve_open_slot()?;
                s.create(directory,&name,options)?;
                self.create_open=Some(directory);
            },
            Request::CreateChecked{directory,name,options,access}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                if !matches!(options.mode&0xf000,0x4000|0x8000){return Err(Error::Unsupported)}
                s.relative_metadata_checked(directory,&name,false,crate::OpenAccess{requested:0,..access})?;
                self.lookup_exclusive=Some(PendingExclusive{directory,name,options,access});
            },
            Request::CreatePathChecked{parent,name,options,access}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                if !matches!(options.mode&0xf000,0x4000|0x8000){return Err(Error::Unsupported)}
                s.open_path_checked(&parent,crate::OpenKind::Directory,true,crate::OpenAccess{requested:1,..access})?;
                self.pending_path=Some(PendingPathOp::Create{name,options,access});
            },
            Request::Create{directory,name,options}=>s.create(directory,&name,options)?,
            Request::Symlink{directory,name,target,options}=>s.symlink(directory,&name,&target,options)?,
            Request::Write{file,offset,bytes,seconds,nanos}=>if let Some(offset)=offset{s.overwrite_at(file,offset,&bytes,seconds,nanos)?}else{s.append(file,&bytes,seconds,nanos)?},
            Request::WriteBatch{entries,seconds,nanos}=>s.write_batch(entries,seconds,nanos)?,
            Request::Chmod{file,uid,mode,seconds,nanos}=>s.chmod(file,uid,mode,seconds,nanos)?,
            Request::Truncate{file,size,seconds,nanos}=>s.truncate(file,size,seconds,nanos)?,
            Request::RenameChecked{source,old,destination,new,seconds,nanos,access}=>{
                crate::file::namespace::validate_name(old.as_bytes())?;crate::file::namespace::validate_name(new.as_bytes())?;
                let access=crate::OpenAccess{requested:3,..access};
                let mut sticky=[None;2];
                for (index,parent) in [source,destination].into_iter().enumerate(){
                    s.authorize_directory(parent,access)?;let stat=s.metadata(parent)?;
                    if stat.mode&0o1000!=0{sticky[index]=Some(stat.uid);}
                }
                s.relative_metadata_checked(source,&old,false,access)?;
                self.lookup_rename=Some(PendingRename{source,old,destination,new,seconds,nanos,access,sticky,destination_lookup:false});
            },
            Request::RenameNoReplace{source,old,destination,new,seconds,nanos}=>s.rename_to_noreplace(source,&old,destination,&new,seconds,nanos)?,
            Request::Link{source,old,destination,new,seconds,nanos}=>s.link(source,&old,destination,&new,seconds,nanos)?,
            Request::RemoveChecked{directory,name,directory_entry,seconds,nanos,access}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                s.authorize_directory(directory,crate::OpenAccess{requested:3,..access})?;
                let parent=s.metadata(directory)?;
                if parent.mode&0o1000!=0 {
                    s.relative_metadata_checked(directory,&name,false,access)?;
                    self.lookup_remove=Some(PendingRemove{directory,name,directory_entry,seconds,nanos,
                        sticky_owner:Some(parent.uid),uid:access.uid});
                } else if directory_entry {
                    s.rmdir(directory,&name,seconds,nanos)?;
                } else {
                    s.unlink(directory,&name,seconds,nanos)?;
                }
            },
            Request::RemovePathChecked{parent,name,directory_entry,seconds,nanos,access}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                s.open_path_checked(&parent,crate::OpenKind::Directory,true,crate::OpenAccess{requested:3,..access})?;
                self.pending_path=Some(PendingPathOp::Remove{name,directory_entry,seconds,nanos,access});
            },
            Request::Remove{directory,name,directory_entry,seconds,nanos}=>if directory_entry{s.rmdir(directory,&name,seconds,nanos)?}else{s.unlink(directory,&name,seconds,nanos)?},
            Request::Sync{file,data_only}=>if data_only{s.fdatasync(file)?}else{s.fsync(file)?},
            Request::Close(id)=>{s.close(id)?;if s.fg_idle(){return Ok(Some(SessionEvent::Closed(id)))}}
        }Ok(None)
    }
}
