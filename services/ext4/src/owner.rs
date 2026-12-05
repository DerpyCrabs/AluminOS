#![forbid(unsafe_code)]
//! Task-owned filesystem request dispatcher. Admission and completion transfer
//! owned values; only poll touches the session/device. No locks or waits here.
//! A runtime can keep its mailbox lock separate and park clients outside it.
extern crate alloc;
use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_block::BlockDevice;
use crate::{CreateOptions, DirectoryCursor, Error, FileId, SessionEvent, WriteSession};

pub const MAX_REQUESTS: usize = 32;
pub const MAX_PAYLOAD_BYTES: usize = 8 * crate::MAX_READ_BYTES;
#[derive(Default,Clone,Copy,Debug,PartialEq,Eq)]
pub struct ReadStats {pub started:u64,pub peak_active:usize,pub barrier_waits:u64}
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId { owner: u64, sequence: u64 }

pub enum Request {
    OpenChecked { path: String, kind: crate::OpenKind, follow: bool, access: crate::OpenAccess },
    Open { path: String, kind: crate::OpenKind, follow: bool },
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
    ReadLinkChecked { directory:FileId,name:String,access:crate::OpenAccess },
    ReadLink { directory: FileId, name: String },
    /// Lookup and optional creation complete before another request executes.
    /// A creation-only policy error is applied only when the name is absent.
    OpenOrCreateChecked { directory: FileId, name: String, create: Result<CreateOptions,Error>, access: crate::OpenAccess, follow: bool },
    /// Exclusive regular-file creation and open without interleaved requests.
    CreateOpenChecked { directory: FileId, name: String, options: CreateOptions, access: crate::OpenAccess },
    CreateOpen { directory: FileId, name: String, options: CreateOptions },
    CreateChecked { directory: FileId, name: String, options: CreateOptions, access: crate::OpenAccess },
    Create { directory: FileId, name: String, options: CreateOptions },
    Symlink { directory: FileId, name: String, target: Vec<u8>, options: CreateOptions },
    /// None appends; Some writes existing bytes or extends EOF, including a sparse gap.
    Write { file: FileId, offset: Option<u64>, bytes: Vec<u8>, seconds: u64, nanos: u32 },
    Chmod { file: FileId, uid: u32, mode: u16, seconds: u64, nanos: u32 },
    Truncate { file: FileId, size: u64, seconds: u64, nanos: u32 },
    RenameChecked { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32, access: crate::OpenAccess },
    RenameNoReplace { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32 },
    Link { source: FileId, old: String, destination: FileId, new: String, seconds: u64, nanos: u32 },
    RemoveChecked { directory: FileId, name: String, directory_entry: bool, seconds: u64, nanos: u32, access: crate::OpenAccess },
    Remove { directory: FileId, name: String, directory_entry: bool, seconds: u64, nanos: u32 },
    Sync { file: FileId, data_only: bool },
    Close(FileId),
}
impl Request {
    // Read-only metadata work still waits for the serialized device owner,
    // but must not discard useful read-ahead merely because a file is opened
    // or inspected. Mutation barriers and orphan close retain cancellation.
    fn cancels_readahead(&self)->bool {
        !matches!(self,Self::Read{..}|Self::OpenChecked{..}|Self::Open{..}
            |Self::OpenRelativeChecked{..}|Self::OpenRelative{..}|Self::Metadata(_)
            |Self::DirectoryPath(_)|Self::PathMetadataChecked{..}|Self::RelativeMetadataChecked{..}
            |Self::PathMetadata{..}|Self::RelativeMetadata{..}|Self::ReadDirectory{..}
            |Self::ReadLinkChecked{..}|Self::ReadLink{..})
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
            Self::ReadLinkChecked{name,..}|Self::ReadLink{name,..} => string(name,255)?.checked_add(4095).ok_or(Error::Io(aluminos_block::Error::Resources))?,
            Self::OpenOrCreateChecked{name,..}|Self::CreateOpenChecked{name,..}|Self::CreateChecked{name,..}|Self::Create{name,..}|Self::CreateOpen{name,..}|Self::RemoveChecked{name,..}|Self::Remove{name,..} => string(name,255)?,
            Self::Symlink{name,target,..} => {
                if target.len()>4095{return Err(Error::Unsupported)}
                string(name,255)?.checked_add(target.capacity()).ok_or(Error::Io(aluminos_block::Error::Resources))?
            },
            Self::Write{bytes,..} => {if bytes.len()>crate::MAX_WRITE_BYTES{return Err(Error::Unsupported)} bytes.capacity()},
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
struct Queued { id: RequestId, charge: usize, request: Request }
struct Finished { id: RequestId, charge: usize, result: Result<SessionEvent,Error> }
/// FIFO admission with bounded independent read completion. Mutations and
/// metadata operations are barriers. Uncollected results count against
/// both limits, so slow clients cannot grow a hidden completion queue. Drop is
/// not cancellation: transport ownership/quarantine rules still apply.
pub struct Owner<D:BlockDevice> {
    session: WriteSession<D>,
    queued: VecDeque<Queued>,
    finished: VecDeque<Finished>,
    active: Option<(RequestId,usize)>,
    reads: Vec<(RequestId,usize)>,
    read_stats: ReadStats,
    create_open: Option<FileId>,
    lookup_create: Option<PendingCreate>,
    lookup_exclusive: Option<PendingExclusive>,
    missing_create: bool,
    lookup_remove: Option<PendingRemove>,
    lookup_rename: Option<PendingRename>,
    directory_path: Option<crate::owner_path::Path>,
    identity: u64,
    next: u64,
    payload: usize,
    failed: bool,
}
impl<D:BlockDevice> Owner<D> {
    pub fn new(session: WriteSession<D>) -> Result<Self,WriteSession<D>> {
        if !session.idle(){return Err(session)}
        let Ok(identity)=NEXT_OWNER.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)) else{return Err(session)};
        Ok(Self{session,queued:VecDeque::new(),finished:VecDeque::new(),active:None,reads:Vec::new(),read_stats:ReadStats::default(),create_open:None,lookup_create:None,lookup_exclusive:None,missing_create:false,lookup_remove:None,lookup_rename:None,directory_path:None,identity,next:1,payload:0,failed:false})
    }
    pub fn outstanding(&self)->usize {self.queued.len()+self.finished.len()+self.reads.len()+usize::from(self.active.is_some())}
    pub fn reserved_payload(&self)->usize {self.payload}
    pub fn has_background_reads(&self)->bool{self.session.has_background_reads()}
    pub fn failed(&self)->bool {self.failed}
    pub fn read_stats(&self)->ReadStats{self.read_stats}
    /// No I/O. Failure returns the original request and allocates no ID.
    pub fn submit(&mut self,request:Request)->Result<RequestId,(Error,Request)> {
        let charge=match request.charge(){Ok(n)=>n,Err(e)=>return Err((e,request))};
        if self.failed{return Err((Error::State,request))}
        let count=self.outstanding();
        if self.next==0||count==MAX_REQUESTS||charge>MAX_PAYLOAD_BYTES-self.payload{return Err((Error::Io(aluminos_block::Error::Resources),request))}
        if self.queued.try_reserve(1).is_err()||self.finished.try_reserve(count+1-self.finished.len()).is_err(){return Err((Error::Io(aluminos_block::Error::Resources),request))}
        let id=RequestId{owner:self.identity,sequence:self.next};self.next=self.next.checked_add(1).unwrap_or(0);
        self.queued.push_back(Queued{id,charge,request});self.payload+=charge;Ok(id)
    }
    /// A queued barrier cannot run until its active predecessor finishes.
    /// Conservatively classify queued read admission through the live session.
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if !self.finished.is_empty(){return Ok(crate::ProgressState::Ready)}
        if self.failed{return Err(Error::State)}
        if self.active.is_none()&&self.reads.is_empty(){
            if !self.has_background_reads(){return Ok(crate::ProgressState::Ready)}
            if let Some(Queued{request:Request::Close(file),..})=self.queued.front(){
                if self.session.can_close_while_background(*file)!=Ok(false){return Ok(crate::ProgressState::Ready)}
            }
        }
        self.session.prepare_progress()
    }
    /// Activate hardware interrupts on the underlying block device while idle.
    pub fn activate_interrupts(&mut self)->Result<(),Error>{
        if self.failed || self.active.is_some() || !self.reads.is_empty() || !self.queued.is_empty() {
            return Err(Error::State);
        }
        self.session.activate_interrupts()
    }
    /// Arm pending reads without consuming their completion. True keeps the
    /// owner runnable while software work or a completed result remains.
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if self.failed{return Err(Error::State)}
        if !self.finished.is_empty() || !self.queued.is_empty(){return Ok(true)}
        self.session.prepare_read_wait()
    }
    /// Start at most one request and advance at most one filesystem poll. True means a
    /// new completion is available, not that all outstanding work is finished.
    /// The runtime calls this outside any mailbox/global filesystem lock.
    pub fn poll(&mut self)->bool {
        if !self.failed&&self.active.is_none()&&(self.has_background_reads()||!self.reads.is_empty()||matches!(self.queued.front().map(|q|&q.request),Some(Request::Read{..}))){return self.poll_reads()}

        if let Some((id,charge))=self.active.take(){
            match self.session.poll(){
                Ok(None)=>{self.active=Some((id,charge));false},
                Ok(Some(event))=>{
                    if let Some(mut path)=self.directory_path.take(){
                        match path.advance(&mut self.session,event){
                            Ok(None)=>{self.directory_path=Some(path);self.active=Some((id,charge));return false},
                            result=>{
                                let cleanup=path.release(&mut self.session);
                                if cleanup.is_err(){self.failed=true;}
                                let result=result.and_then(|bytes|bytes.ok_or(Error::State)).and_then(|bytes|cleanup.map(|()|SessionEvent::Path(bytes)));
                                self.complete(id,charge,result);return true
                            }
                        }
                    }

                    if let Some(mut pending)=self.lookup_rename.take(){
                        let result=match event{
                            SessionEvent::Metadata(stat)=>pending.authorize(stat).and_then(|()|{
                                if pending.destination_lookup{self.begin_rename(pending)}else{
                                    self.session.relative_metadata_checked(pending.destination,&pending.new,false,pending.access)?;
                                    pending.destination_lookup=true;self.lookup_rename=Some(pending);Ok(())
                                }
                            }),
                            _=>Err(Error::Corrupt),
                        };
                        match result{Ok(())=>{self.active=Some((id,charge));return false},Err(error)=>{self.complete(id,charge,Err(error));return true}}
                    }
                    if let Some(pending)=self.lookup_remove.take(){
                        let result=match event{
                            SessionEvent::Metadata(stat)=>{
                                if pending.sticky_owner.is_some_and(|owner|pending.uid!=owner&&pending.uid!=stat.uid){Err(Error::Denied)}
                                else if pending.directory_entry{self.session.rmdir(pending.directory,&pending.name,pending.seconds,pending.nanos)}
                                else{self.session.unlink(pending.directory,&pending.name,pending.seconds,pending.nanos)}
                            },
                            _=>Err(Error::Corrupt),
                        };
                        match result{Ok(())=>{self.active=Some((id,charge));return false},Err(error)=>{self.complete(id,charge,Err(error));return true}}
                    }

                    if self.lookup_exclusive.is_some(){
                        let result=if matches!(event,SessionEvent::Metadata(_)){Err(Error::Exists)}else{Err(Error::Corrupt)};
                        self.complete(id,charge,result);return true
                    }
                    if let Some(parent)=self.create_open.take(){
                        match event{
                            SessionEvent::Created{directory,inode} if directory==parent=>{
                                match self.session.open_inode(inode){
                                    Ok(())=>{self.active=Some((id,charge));return false},
                                    Err(error)=>{self.complete(id,charge,Err(error));return true},
                                }
                            },
                            _=>{self.failed=true;self.complete(id,charge,Err(Error::Corrupt));return true},
                        }
                    }
                    self.complete(id,charge,Ok(event));true
                },
                Err(Error::NotFound) if self.lookup_rename.as_ref().is_some_and(|p|p.destination_lookup)=>{
                    let pending=self.lookup_rename.take().unwrap();
                    match self.begin_rename(pending){
                        Ok(())=>{self.active=Some((id,charge));false},
                        Err(error)=>{self.complete(id,charge,Err(error));true},
                    }
                },
                Err(Error::NotFound) if self.lookup_exclusive.is_some()=>{
                    let pending=self.lookup_exclusive.take().unwrap();
                    let result=Self::creation_options(&self.session,pending.directory,pending.options,pending.access)
                        .and_then(|options|self.session.create(pending.directory,&pending.name,options));
                    match result{Ok(())=>{self.active=Some((id,charge));false},Err(error)=>{self.complete(id,charge,Err(error));true}}
                },
                Err(Error::NotFound) if self.lookup_create.is_some()=>{
                    let pending=self.lookup_create.take().unwrap();
                    match self.begin_missing_create(pending){
                        Ok(())=>{self.active=Some((id,charge));false},
                        Err(error)=>{self.complete(id,charge,Err(error));true},
                    }
                },
                Err(error)=>{
                    // A missing target reached through a dangling final link
                    // must not cause replacement or creation at the link name.
                    let error=if self.missing_create&&error==Error::Exists{Error::Unsupported}else{error};
                    self.complete(id,charge,Err(error));true
                },
            }
        }else if let Some(Queued{id,charge,request})=self.queued.pop_front(){
            if self.failed{self.complete(id,charge,Err(Error::State));return true}
            match self.start(request){
                // Admission itself performs no session poll. Observe ready work
                // now rather than requiring an otherwise empty scheduler turn.
                Ok(None)=>{self.active=Some((id,charge));self.poll()},
                Ok(Some(event))=>{self.complete(id,charge,Ok(event));true},
                Err(error)=>{self.complete(id,charge,Err(error));true},
            }
        }else{false}
    }
    fn poll_reads(&mut self)->bool{
        // Only the consecutive read prefix may overlap. Every other request is
        // an ordering barrier for demand reads, including close and mutations.
        while self.reads.len()<crate::MAX_PARALLEL_READS {
            let Some(Queued{id,charge,request:Request::Read{file,offset,length}})=self.queued.front()else{
                if self.queued.iter().skip(1).any(|q| matches!(q.request, Request::Read{..})) {
                    self.read_stats.barrier_waits = self.read_stats.barrier_waits.saturating_add(1);
                }
                break
            };
            let (id,charge,file,offset,length)=(*id,*charge,*file,*offset,*length);
            if self.reads.try_reserve(1).is_err(){
                self.queued.pop_front();self.finished.push_back(Finished{id,charge,result:Err(Error::Io(aluminos_block::Error::Resources))});return true
            }
            match self.session.begin_read_lane(id.sequence,file,offset,length){
                Ok(())=>{self.queued.pop_front();self.reads.push((id,charge));self.read_stats.started=self.read_stats.started.saturating_add(1);self.read_stats.peak_active=self.read_stats.peak_active.max(self.reads.len());},
                Err(Error::Io(aluminos_block::Error::Busy))=>break,
                Err(e)=>{self.queued.pop_front();self.finished.push_back(Finished{id,charge,result:Err(e)});return true},
            }
        }
        // A speculative lane owns its snapshot, not the descriptor table.
        // Once all demand indices have retired, ordinary close can acknowledge
        // without cancelling that work. Reclaiming an orphan remains a barrier.
        if self.reads.is_empty(){
            if let Some(Queued{id,charge,request:Request::Close(file)})=self.queued.front(){
                let (id,charge,file)=(*id,*charge,*file);
                let result=self.session.close_while_background(file);
                if !matches!(result,Ok(false)){
                    self.queued.pop_front();
                    self.finished.push_back(Finished{id,charge,result:result.map(|_|SessionEvent::Closed(file))});
                    return true
                }
            }
        }
        if self.queued.front().is_some_and(|q|q.request.cancels_readahead()){
            self.session.cancel_background_reads();
        }
        if self.reads.is_empty()&&!self.has_background_reads(){return false}
        match self.session.poll_read_lanes(){
            Ok(None)=>false,
            Ok(Some((token,bytes)))=>{
                let index=self.reads.iter().position(|(id,_)|id.sequence==token).expect("owned read lane");
                let (id,charge)=self.reads.remove(index);
                self.finished.push_back(Finished{id,charge,result:Ok(SessionEvent::Read(bytes))});true
            },
            Err(e)=>{
                // The session retains all unresolved transport ownership.
                // Publish failures but never reuse or extract that device.
                self.failed=true;
                for (id,charge) in self.reads.drain(..){self.finished.push_back(Finished{id,charge,result:Err(e)});}
                true
            },
        }
    }
    fn complete(&mut self,id:RequestId,charge:usize,result:Result<SessionEvent,Error>){
        if let Some(path)=self.directory_path.take(){if path.release(&mut self.session).is_err(){self.failed=true;}}
        self.create_open=None;self.lookup_create=None;self.lookup_exclusive=None;self.missing_create=false;self.lookup_remove=None;self.lookup_rename=None;
        if !self.session.idle(){self.failed=true;}
        self.finished.push_back(Finished{id,charge,result});
    }
    pub fn take(&mut self)->Option<(RequestId,Result<SessionEvent,Error>)>{
        self.finished.pop_front().map(|done|{self.payload-=done.charge;(done.id,done.result)})
    }
    /// No accepted request/result may be abandoned to extract the device owner.
    pub fn into_session(self)->Result<WriteSession<D>,Self>{
        if self.outstanding()!=0||self.failed||!self.session.idle(){return Err(self)}Ok(self.session)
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
            Request::ReadLinkChecked{directory,name,access}=>{s.authorize_directory(directory,crate::OpenAccess{requested:1,..access})?;s.readlink(directory,&name)?;},
            Request::ReadLink{directory,name}=>s.readlink(directory,&name)?,
            Request::OpenOrCreateChecked{directory,name,create,access,follow}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                s.open_relative_checked(directory,&name,crate::OpenKind::Any,follow,access)?;
                self.lookup_create=Some(PendingCreate{directory,name,create,access});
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
                // Search first, without following a final symlink. Existing
                // names need no parent write permission and remain untouched.
                s.relative_metadata_checked(directory,&name,false,crate::OpenAccess{requested:0,..access})?;
                self.lookup_exclusive=Some(PendingExclusive{directory,name,options,access});
            },
            Request::Create{directory,name,options}=>s.create(directory,&name,options)?,
            Request::Symlink{directory,name,target,options}=>s.symlink(directory,&name,&target,options)?,
            Request::Write{file,offset,bytes,seconds,nanos}=>if let Some(offset)=offset{s.overwrite_at(file,offset,&bytes,seconds,nanos)?}else{s.append(file,&bytes,seconds,nanos)?},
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
                // Final symlinks are namespace entries, not paths to authorize.
                // Both lookups and the transaction retain this FIFO request.
                s.relative_metadata_checked(source,&old,false,access)?;
                self.lookup_rename=Some(PendingRename{source,old,destination,new,seconds,nanos,access,sticky,destination_lookup:false});
            },
            Request::RenameNoReplace{source,old,destination,new,seconds,nanos}=>s.rename_to_noreplace(source,&old,destination,&new,seconds,nanos)?,
            Request::Link{source,old,destination,new,seconds,nanos}=>s.link(source,&old,destination,&new,seconds,nanos)?,
            Request::RemoveChecked{directory,name,directory_entry,seconds,nanos,access}=>{
                crate::file::namespace::validate_name(name.as_bytes())?;
                s.authorize_directory(directory,crate::OpenAccess{requested:3,..access})?;
                let parent=s.metadata(directory)?;
                // Keep lookup, sticky-directory ownership check and unlink in
                // the same owner request. Never follow the final symlink.
                s.relative_metadata_checked(directory,&name,false,access)?;
                self.lookup_remove=Some(PendingRemove{directory,name,directory_entry,seconds,nanos,
                    sticky_owner:if parent.mode&0o1000!=0{Some(parent.uid)}else{None},uid:access.uid});
            },
            Request::Remove{directory,name,directory_entry,seconds,nanos}=>if directory_entry{s.rmdir(directory,&name,seconds,nanos)?}else{s.unlink(directory,&name,seconds,nanos)?},
            Request::Sync{file,data_only}=>if data_only{s.fdatasync(file)?}else{s.fsync(file)?},
            Request::Close(id)=>{s.close(id)?;if s.idle(){return Ok(Some(SessionEvent::Closed(id)))}}
        }Ok(None)
    }
}
