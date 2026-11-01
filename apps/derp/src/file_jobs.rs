//! Generation-owned native copy/move jobs. No wire serialization, worker,
//! callback or window registry. Admission and per-item steps are prepared before
//! the app personality admits replies/events and invokes exclusive execution.
use alloc::{string::String,vec::Vec};
use aluminos_filesystem::{Filesystem,AtomicTransfer,TransferMode};
use crate::{Kind,owned_string,connection::ConnectionGeneration,native_backend::{Library,BackendError}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Error{Capacity,Exhausted,Stale,Invalid,Backend(BackendError)}
impl From<BackendError> for Error{fn from(error:BackendError)->Self{Self::Backend(error)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Id{generation:ConnectionGeneration,serial:u64}
impl Id{pub fn generation(self)->ConnectionGeneration{self.generation}pub fn serial(self)->u64{self.serial}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Conflict{Ask,Skip,Replace,KeepBoth}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Status{Queued,Running,Conflict,Completed,Cancelled,Failed}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Outcome{Committed,Failed(BackendError)}
#[derive(Debug)]struct Item{source:String,destination:String}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Failure{pub index:usize,pub error:BackendError}
#[derive(Debug)]pub struct Job{
    id:Id,mode:TransferMode,status:Status,items:Vec<Item>,cursor:usize,
    completed:usize,skipped:usize,bytes:u64,errors:Vec<Failure>,policy:Conflict,answer:Option<Conflict>,
}
impl Job{
    pub fn id(&self)->Id{self.id}pub fn mode(&self)->TransferMode{self.mode}pub fn status(&self)->Status{self.status}
    pub fn total(&self)->usize{self.items.len()}pub fn completed(&self)->usize{self.completed}pub fn skipped(&self)->usize{self.skipped}
    /// Logical source bytes successfully committed, even for immutable-lease
    /// copies without physical payload copying. Skipped/failed items add zero.
    pub fn bytes(&self)->u64{self.bytes}pub fn errors(&self)->&[Failure]{&self.errors}
    pub fn source(&self,index:usize)->Option<&str>{self.items.get(index).map(|item|item.source.as_str())}
    pub fn current(&self)->&str{self.source(self.cursor.min(self.items.len().saturating_sub(1))).unwrap_or("")}
    pub fn conflict(&self)->Option<&str>{(self.status==Status::Conflict).then(||self.items[self.cursor].destination.as_str())}
    fn fail(&mut self,error:BackendError){debug_assert!(self.errors.len()<self.errors.capacity());self.errors.push(Failure{index:self.cursor,error});self.advance();}
    fn advance(&mut self){self.cursor+=1;self.answer=None;self.status=if self.cursor==self.items.len(){if self.errors.is_empty(){Status::Completed}else{Status::Failed}}else{Status::Running};}
}
#[derive(Debug)]pub struct Admission{job:Job}
impl Admission{pub fn id(&self)->Id{self.job.id}}
#[derive(Debug)]pub struct Step{id:Id,cursor:usize,revision:u64,source:String,destination:String,mode:TransferMode,replace:bool,logical_bytes:u64,next_bytes:u64}
impl Step{
    pub fn id(&self)->Id{self.id}pub fn source(&self)->&str{&self.source}pub fn destination(&self)->&str{&self.destination}
    pub fn replacing(&self)->bool{self.replace}pub fn mode(&self)->TransferMode{self.mode}pub fn logical_bytes(&self)->u64{self.logical_bytes}
}
pub struct Jobs{generation:Option<ConnectionGeneration>,last:u64,next:u64,records:Vec<Job>}
fn owned(value:&str)->Result<String,Error>{owned_string(value).map_err(|_|Error::Capacity)}
fn within(path:&str,parent:&str)->bool{path==parent||path.strip_prefix(parent).is_some_and(|tail|tail.starts_with('/'))}
fn join(directory:&str,name:&str)->Result<String,Error>{let mut path=owned(directory)?;path.try_reserve(name.len().checked_add(1).ok_or(Error::Capacity)?).map_err(|_|Error::Capacity)?;if !directory.is_empty(){path.push('/');}path.push_str(name);Ok(path)}
impl Jobs{
    pub const fn new()->Self{Self{generation:None,last:0,next:1,records:Vec::new()}}
    pub fn activate(&mut self,generation:ConnectionGeneration)->Result<(),Error>{if self.generation.is_some()||generation.0==0||generation.0<=self.last{return Err(Error::Stale);}self.generation=Some(generation);self.last=generation.0;Ok(())}
    pub fn stop(&mut self,generation:ConnectionGeneration){if self.generation==Some(generation){self.generation=None;self.records.clear();}}
    pub fn records(&self)->&[Job]{&self.records}
    pub fn get(&self,id:Id)->Option<&Job>{if self.generation!=Some(id.generation){return None;}self.records.iter().find(|job|job.id==id)}
    /// Reserve metadata before the personality prepares its complete {id}
    /// reply. Dropping Admission consumes neither an ID nor a job record.
    pub fn prepare<F:Filesystem>(&mut self,library:&mut Library<F>,mode:TransferMode,paths:&[String],destination:&str,policy:Conflict)->Result<Admission,Error>{
        let generation=self.generation.ok_or(Error::Stale)?;self.next.checked_add(1).ok_or(Error::Exhausted)?;
        if !library.editable(){return Err(BackendError::ReadOnly.into());}
        if paths.is_empty(){return Err(Error::Invalid);}
        if library.resolve(destination,false)?.kind!=Kind::Directory{return Err(BackendError::NotDirectory.into());}
        let mut sources=Vec::new();sources.try_reserve_exact(paths.len()).map_err(|_|Error::Capacity)?;
        for path in paths{if !crate::native_backend::valid_relative(path,false){return Err(Error::Invalid);}sources.push(owned(path)?);}
        sources.sort_unstable();sources.dedup();
        // The immediate lexical predecessor need not be the ancestor: e.g.
        // folder-else sorts between folder and folder/child. Search every
        // component prefix in the sorted retained set, without allocating.
        let mut kept=0;
        for index in 0..sources.len(){
            let path=&sources[index];
            let nested=path.match_indices('/').any(|(end,_)|sources[..kept].binary_search_by(|parent|parent.as_str().cmp(&path[..end])).is_ok());
            if !nested{sources.swap(kept,index);kept+=1;}
        }
        sources.truncate(kept);
        let mut items=Vec::new();items.try_reserve_exact(sources.len()).map_err(|_|Error::Capacity)?;
        let mut errors=Vec::new();errors.try_reserve_exact(sources.len()).map_err(|_|Error::Capacity)?;
        for source in sources{
            library.entry(&source)?;
            if within(destination,&source){return Err(Error::Invalid);}
            let target=join(destination,source.rsplit('/').next().ok_or(Error::Invalid)?)?;
            items.push(Item{source,destination:target});
        }
        self.records.try_reserve(1).map_err(|_|Error::Capacity)?;
        Ok(Admission{job:Job{id:Id{generation,serial:self.next},mode,status:Status::Queued,items,cursor:0,completed:0,skipped:0,bytes:0,errors,policy,answer:None}})
    }
    /// No allocation, callback or yield may intervene between the caller's
    /// preparation of reply/event ownership and this exclusive publication.
    pub fn commit(&mut self,admission:Admission)->Result<Id,Error>{
        let id=admission.id();if self.generation!=Some(id.generation)||id.serial!=self.next||self.records.len()==self.records.capacity(){return Err(Error::Stale);}
        self.next=self.next.checked_add(1).ok_or(Error::Exhausted)?;self.records.push(admission.job);Ok(id)
    }
    pub fn cancel(&mut self,id:Id)->Result<(),Error>{let job=self.job_mut(id)?;if matches!(job.status,Status::Queued|Status::Running|Status::Conflict){job.status=Status::Cancelled;job.answer=None;}Ok(())}
    /// Report a pre-commit preparation failure using storage reserved with the
    /// job. The owner calls this without yielding after observing this item.
    pub fn fail_current(&mut self,id:Id,error:BackendError)->Result<(),Error>{let job=self.job_mut(id)?;if !matches!(job.status,Status::Queued|Status::Running){return Err(Error::Stale);}job.fail(error);Ok(())}
    pub fn decide(&mut self,id:Id,choice:Conflict,all:bool)->Result<(),Error>{
        let job=self.job_mut(id)?;if job.status!=Status::Conflict||choice==Conflict::Ask{return Err(Error::Invalid);}
        job.answer=Some(choice);if all{job.policy=choice;}job.status=Status::Running;Ok(())
    }
    fn job_mut(&mut self,id:Id)->Result<&mut Job,Error>{if self.generation!=Some(id.generation){return Err(Error::Stale);}self.records.iter_mut().find(|job|job.id==id).ok_or(Error::Stale)}
    /// Observe one item and reserve its source/destination ownership. No native
    /// namespace change occurs here. Capacity failure is retryable. The step
    /// pins the Library revision, not merely its path spelling or job cursor.
    pub fn prepare_step<F:Filesystem>(&mut self,library:&mut Library<F>)->Result<Option<Step>,Error>{
        let Some(index)=self.records.iter().position(|job|matches!(job.status,Status::Queued|Status::Running))else{return Ok(None);};
        let job=&mut self.records[index];
        let result=(||{let item=&job.items[job.cursor];
        let exists=match library.entry(&item.destination){Ok(_)=>true,Err(BackendError::Missing)=>false,Err(error)=>return Err(error.into())};
        let choice=job.answer.unwrap_or(job.policy);
        if exists&&choice==Conflict::Ask{job.status=Status::Conflict;return Ok(None);}
        if exists&&choice==Conflict::Skip{job.skipped+=1;job.completed+=1;job.advance();return Ok(None);}
        let destination=if exists&&choice==Conflict::KeepBoth{unused(library,&item.destination)?}else{owned(&item.destination)?};
        let source=owned(&item.source)?;let logical_bytes=library.tree_bytes(&source)?;
        let next_bytes=job.bytes.checked_add(logical_bytes).ok_or(Error::Backend(BackendError::TooLarge))?;
        let step=Step{id:job.id,cursor:job.cursor,revision:library.revision(),source,destination,mode:job.mode,replace:exists&&choice==Conflict::Replace,logical_bytes,next_bytes};
        job.status=Status::Running;Ok(Some(step))})();
        match result{
            Err(Error::Backend(error))if error!=BackendError::Capacity=>{job.fail(error);Ok(None)},
            result=>result,
        }
    }
    /// Caller has prepared all reply/event ownership. Revalidate immediately
    /// before atomic storage mutation; changed source versions require a new
    /// observed step. Progress/error storage was reserved at admission.
    pub fn execute<F:AtomicTransfer>(&mut self,library:&mut Library<F>,step:Step)->Result<Outcome,Error>{
        let job=self.job_mut(step.id)?;
        if job.status!=Status::Running||job.cursor!=step.cursor||library.revision()!=step.revision{return Err(Error::Stale);}
        let outcome=match library.transfer_entry(&step.source,&step.destination,step.mode,step.replace){
            Ok(())=>{job.bytes=step.next_bytes;job.completed+=1;Outcome::Committed},
            Err(error)=>{job.fail(error);return Ok(Outcome::Failed(error));},
        };job.advance();Ok(outcome)
    }
}
impl Default for Jobs{fn default()->Self{Self::new()}}
fn unused<F:Filesystem>(library:&mut Library<F>,path:&str)->Result<String,Error>{
    let split=path.rfind('/');let directory=split.map(|i|&path[..i]).unwrap_or("");let name=split.map(|i|&path[i+1..]).unwrap_or(path);
    let folder=library.entry(path)?.kind==Kind::Directory;
    let dot=(!folder).then(||name.rfind('.').filter(|i|*i>0)).flatten();let(stem,extension)=dot.map(|i|(&name[..i],&name[i..])).unwrap_or((name,""));
    let mut number=2u64;
    loop{
        let mut digits=[0;20];let mut at=20;let mut n=number;loop{at-=1;digits[at]=b'0'+(n%10)as u8;n/=10;if n==0{break;}}
        let len=stem.len().checked_add(extension.len()).and_then(|n|n.checked_add(23)).ok_or(Error::Capacity)?;
        let mut name=String::new();name.try_reserve_exact(len).map_err(|_|Error::Capacity)?;name.push_str(stem);name.push_str(" (");
        for digit in &digits[at..]{name.push(char::from(*digit));}name.push(')');name.push_str(extension);
        let candidate=join(directory,&name)?;
        match library.entry(&candidate){Err(BackendError::Missing)=>return Ok(candidate),Ok(_)=>{},Err(error)=>return Err(error.into())}
        number=number.checked_add(1).ok_or(Error::Exhausted)?;
    }
}
