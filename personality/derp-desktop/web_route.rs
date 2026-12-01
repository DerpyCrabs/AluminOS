//! Explicitly activated native frontend route, owned by the existing UI owner.
//! Global browser request-ID admission belongs to the caller, before start().
use alloc::vec::Vec;
use aluminos_derp::{connection::ConnectionGeneration,local::{Ledger,Key,Reply,Body,Delivery,Decision,Output,TerminalFailure},native_backend::Library};
use aluminos_filesystem::{AtomicReplace,ReadSnapshot,FileReader};
use aluminos_http::{Header,client::Request};
use crate::web;
pub const ORIGIN:&str="https://derp.in-os.aluminos.test";
pub const HOST:&str="derp.in-os.aluminos.test";
pub const APP_URL:&str="https://derp.in-os.aluminos.test/desktop";
pub const NAMESPACE:&str="in-os:aluminos-library";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error{Unavailable,Stale,NotDrained,Capacity,State}
pub(crate) type Create<F>=fn(&mut Library<F>,&str,&str)->Result<(),aluminos_derp::native_backend::BackendError>;
pub(crate) type Transfer<F>=fn(&mut Library<F>,&str,&str,aluminos_filesystem::TransferMode,bool)->Result<(),aluminos_derp::native_backend::BackendError>;
type JobExecute<F>=fn(&mut aluminos_derp::file_jobs::Jobs,&mut Library<F>,aluminos_derp::file_jobs::Step)->Result<aluminos_derp::file_jobs::Outcome,aluminos_derp::file_jobs::Error>;
enum MutationError<E>{Stale,Operation(E)}
fn target_plan(windows:Option<&mut aluminos_derp::Windows>,change:Option<aluminos_derp::path_targets::Mutation<'_>>)->Result<Option<aluminos_derp::path_targets::WindowUpdate>,aluminos_derp::Error>{
    match (windows,change){(Some(windows),Some(change))=>windows.prepare_path_change(NAMESPACE,change).map(Some),_=>Ok(None)}
}
fn target_transaction<T,E>(windows:Option<&mut aluminos_derp::Windows>,targets:Option<aluminos_derp::path_targets::WindowUpdate>,preferences:&mut aluminos_derp::preferences::Preferences,update:Option<aluminos_derp::preferences::Update>,operation:impl FnOnce()->Result<T,E>)->Result<T,MutationError<E>>{
    let commit=||transaction(preferences,update,operation);
    match targets{
        Some(targets)=>windows.ok_or(MutationError::Stale)?.commit_path_change_with(targets,commit).map_err(|error|match error{aluminos_derp::path_targets::CommitError::Stale(_)=>MutationError::Stale,aluminos_derp::path_targets::CommitError::Operation{error,..}=>error}),
        None=>commit(),
    }
}
enum WireFailure{Response(Reply),Error(web::WebError)}
fn transaction<T,E>(preferences:&mut aluminos_derp::preferences::Preferences,update:Option<aluminos_derp::preferences::Update>,operation:impl FnOnce()->Result<T,E>)->Result<T,MutationError<E>>{
    match update{Some(update)=>preferences.commit_with(update,operation).map_err(|error|match error{aluminos_derp::preferences::CommitError::Stale(_)=>MutationError::Stale,aluminos_derp::preferences::CommitError::Operation{error,..}=>MutationError::Operation(error)}),None=>operation().map_err(MutationError::Operation)}
}
struct Event{key:Key,bytes:Option<Vec<u8>>,queued:usize}
struct Reader<R>{key:Key,file:R,offset:u64,end:u64,done:bool}
pub struct Route<F:AtomicReplace+ReadSnapshot>{
    library:Library<F>,assets:&'static[(&'static str,&'static str,&'static[u8])],
    ledger:Ledger,streams:Vec<Key>,generation:Option<ConnectionGeneration>,last:u64,revision:(u64,u64),preferences:aluminos_derp::preferences::Preferences,
    readers:Vec<Reader<F::Reader>>,create:Option<Create<F>>,transfer:Option<Transfer<F>>,events:Vec<Event>,jobs:aluminos_derp::file_jobs::Jobs,execute:Option<JobExecute<F>>,retained_targets:bool,
}
impl<F:AtomicReplace+ReadSnapshot> Route<F>{
    pub fn new(library:Library<F>,assets:&'static[(&'static str,&'static str,&'static[u8])])->Result<Self,Error>{
        if !assets.iter().any(|(path,_,_)|*path=="/index.html"){return Err(Error::Unavailable);}
        let preferences=aluminos_derp::preferences::Preferences::new();let revision=(library.revision(),preferences.revision());Ok(Self{library,assets,ledger:Ledger::memory_backed(),streams:Vec::new(),generation:None,last:0,revision,readers:Vec::new(),preferences,create:None,transfer:None,events:Vec::new(),jobs:aluminos_derp::file_jobs::Jobs::new(),execute:None,retained_targets:false})
    }
    pub fn activate(&mut self,generation:ConnectionGeneration)->Result<(),Error>{
        if self.generation.is_some()||self.ledger.active()!=0{return Err(Error::NotDrained);}
        if generation.0==0||generation.0<=self.last{return Err(Error::Stale);}
        self.jobs.activate(generation).map_err(|_|Error::State)?;
        self.generation=Some(generation);self.last=generation.0;Ok(())
    }
    pub fn stop(&mut self,generation:ConnectionGeneration){
        if self.generation==Some(generation){self.generation=None;}
        self.jobs.stop(generation);
        self.ledger.cancel_generation(generation);
        self.events.retain(|event|event.key.generation()!=generation);
    }
    pub fn library(&mut self)->&mut Library<F>{&mut self.library}
    pub fn library_revision(&self)->u64{self.library.revision()}
    pub fn active(&self)->usize{self.ledger.active()}
    pub fn generation(&self)->Option<ConnectionGeneration>{self.generation}
    pub fn retired(&self,generation:ConnectionGeneration)->bool{self.ledger.retired(generation)}
    pub fn with_retained_targets(mut self)->Self{self.retained_targets=true;self}
    fn windows_admission(&self,windows:Option<&aluminos_derp::Windows>)->Result<(),Error>{
        match windows{Some(windows)if windows.namespace()!=NAMESPACE=>Err(Error::State),None if self.retained_targets=>Err(Error::State),_=>Ok(())}
    }
    pub fn start(&mut self,generation:ConnectionGeneration,request:&Request)->Result<Key,Error>{self.start_inner(generation,request,None)}
    pub fn start_with_windows(&mut self,generation:ConnectionGeneration,request:&Request,windows:&mut aluminos_derp::Windows)->Result<Key,Error>{self.start_inner(generation,request,Some(windows))}
    fn start_inner(&mut self,generation:ConnectionGeneration,request:&Request,windows:Option<&mut aluminos_derp::Windows>)->Result<Key,Error>{
        self.windows_admission(windows.as_deref())?;
        let active=self.generation.ok_or(Error::Unavailable)?;if active!=generation{return Err(Error::Stale);}
        let path=request.path.split(|byte|*byte==b'?').next().unwrap_or(b"");
        let stream=request.method==b"GET"&&path==b"/api/events/stream";
        let media=request.method==b"GET"&&path.starts_with(b"/api/media/");
        if stream{self.streams.try_reserve(1).map_err(|_|Error::Capacity)?;}
        if media{self.readers.try_reserve(1).map_err(|_|Error::Capacity)?;}
        let key=self.ledger.reserve(generation).map_err(|_|Error::Capacity)?;
        // No foreign callback, yield or ownership handoff spans this reservation.
        let mut reader=None;
        let response=if media{
            web::media_plan(&mut self.library,request).map(|plan|{reader=plan.reader;plan.reply}).map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State})
        }else{self.response(path,request,windows)};
        match response{
            Ok(reply)if self.generation==Some(generation)=>{
                if self.ledger.commit(key,reply).is_err(){self.ledger.abort(key);return Err(Error::State);}
                if stream{self.streams.push(key);}
                if let Some((file,offset,end))=reader{self.readers.push(Reader{key,file,offset,end,done:false});}Ok(key)
            },
            result=>{self.ledger.abort(key);Err(match result{Err(error)=>error,Ok(_)=>Error::Stale})}
        }
    }
    fn response(&mut self,path:&[u8],request:&Request,windows:Option<&mut aluminos_derp::Windows>)->Result<Reply,Error>{
        if path==b"/api/file-jobs"||path.starts_with(b"/api/file-jobs/"){
            let response=if self.execute.is_some(){crate::file_jobs::dispatch(&mut self.jobs,&mut self.library,request)}else{web::failure(501,"Native file operations are not installed")};
            return response.map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State});
        }

        if matches!(path,b"/api/files/rename"|b"/api/files/copy"){
            return self.transfer_response(request,path==b"/api/files/rename",windows);
        }

        if path==b"/api/files/delete"{return self.remove_response(request,windows);}
        if path==b"/api/files/create"{
            let response=match self.create{Some(create)=>crate::file_mutation::dispatch(&mut self.library,create,request),None=>web::failure(501,"Native file creation/removal is not installed")};return response.map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State});
        }
        if path==b"/api/settings"||path.starts_with(b"/api/settings/"){
            return crate::preferences::dispatch(&mut self.preferences,request).map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State});
        }
        if request.method==b"GET"||request.method==b"HEAD"{
            let lookup=if path==b"/desktop"||path==b"/desktop/"{b"/index.html".as_slice()}else{path};
            if let Some((_,mime,source))=self.assets.iter().find(|(path,_,_)|path.as_bytes()==lookup){
                let mut bytes=Vec::new();if request.method==b"GET"{bytes.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;bytes.extend_from_slice(source);}
                let mut name=Vec::new();name.try_reserve_exact(12).map_err(|_|Error::Capacity)?;name.extend_from_slice(b"content-type");let mut value=Vec::new();value.try_reserve_exact(mime.len()).map_err(|_|Error::Capacity)?;value.extend_from_slice(mime.as_bytes());
                let mut headers=Vec::new();headers.try_reserve_exact(1).map_err(|_|Error::Capacity)?;headers.push(Header{name,value});return Ok(Reply{status:200,headers,body:Body::Finite(bytes)});
            }
        }
        if !path.starts_with(b"/api/"){return Ok(Reply{status:404,headers:Vec::new(),body:Body::Finite(Vec::new())});}
        web::dispatch(&mut self.library,request).map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State})
    }
    fn transfer_response(&mut self,request:&Request,rename:bool,mut windows:Option<&mut aluminos_derp::Windows>)->Result<Reply,Error>{
        let failure=|status,message|web::failure(status,message).map_err(|_|Error::Capacity);
        let Some(transfer)=self.transfer else{return failure(501,"Native file transfer is not installed");};
        if request.method!=b"POST"{return failure(501,"Native file transfer method is not installed");}
        if !self.library.editable(){return failure(403,"Path is not editable");}
        let plan=match crate::file_transfer::prepare(request,rename){Ok(plan)=>plan,Err(web::WebError::Capacity)=>return Err(Error::Capacity),Err(web::WebError::Invalid)=>return failure(400,"Invalid native file transfer")};
        if plan.source==plan.destination{return match self.library.entry(&plan.source){Ok(_)=>failure(409,"Destination already exists"),Err(error)=>web::backend(error).map_err(|_|Error::Capacity)};}
        let update=match self.metadata_plan(&plan.source,&plan.destination,plan.mode,false){Ok(update)=>update,Err(aluminos_derp::Error::Capacity)=>return Err(Error::Capacity),Err(aluminos_derp::Error::Path)=>return failure(400,"Invalid native metadata path"),Err(_)=>return failure(500,"Native metadata admission failed")};
        let change=rename.then_some(aluminos_derp::path_targets::Mutation::Move{source:&plan.source,destination:&plan.destination,replace:false});
        let targets=target_plan(windows.as_deref_mut(),change).map_err(|error|match error{aluminos_derp::Error::Capacity=>Error::Capacity,_=>Error::State})?;
        let events=self.prepare_events(&plan.events)?;
        let library=&mut self.library;
        match target_transaction(windows,targets,&mut self.preferences,update,||transfer(library,&plan.source,&plan.destination,plan.mode,false)){
            Ok(())=>{self.events.extend(events);Ok(plan.reply)},
            Err(MutationError::Stale)=>failure(409,"Native metadata changed before transfer"),
            Err(MutationError::Operation(aluminos_derp::native_backend::BackendError::Conflict))=>failure(409,"Destination already exists"),
            Err(MutationError::Operation(error))=>web::backend(error).map_err(|_|Error::Capacity),
        }
    }
    fn metadata_plan(&self,source:&str,destination:&str,mode:aluminos_filesystem::TransferMode,replace:bool)->Result<Option<aluminos_derp::preferences::Update>,aluminos_derp::Error>{
        use aluminos_derp::preferences::{Operation,PathChange};
        let change=if mode==aluminos_filesystem::TransferMode::Move{Some(PathChange::Move{source,destination,replace})}else if replace{Some(PathChange::Remove(destination))}else{None};
        change.map(|change|self.preferences.prepare(Operation::Paths(change))).transpose()
    }
    fn remove_response(&mut self,request:&Request,mut windows:Option<&mut aluminos_derp::Windows>)->Result<Reply,Error>{
        let failure=|status,message|web::failure(status,message).map_err(|_|Error::Capacity);
        let Some(create)=self.create else{return failure(501,"Native file creation/removal is not installed");};
        if request.method!=b"POST"{return failure(501,"Native file mutation method is not installed");}
        let object=match crate::web_json::Object::parse(&request.body){Ok(object)=>object,Err(web::WebError::Capacity)=>return Err(Error::Capacity),Err(_)=>return failure(400,"Invalid native file mutation")};
        let path=match object.string("path"){Ok(path)=>path,Err(_)=>return failure(400,"Invalid native file mutation")};
        if let Err(error)=self.library.removal_kind(path){return match error{aluminos_derp::native_backend::BackendError::Storage(aluminos_filesystem::Error::DirectoryNotEmpty)=>failure(501,"Recursive native directory deletion is not installed"),error=>web::backend(error).map_err(|_|Error::Capacity)};}
        let update=match self.preferences.prepare(aluminos_derp::preferences::Operation::Paths(aluminos_derp::preferences::PathChange::Remove(path))){Ok(update)=>update,Err(aluminos_derp::Error::Capacity)=>return Err(Error::Capacity),Err(_)=>return failure(500,"Native metadata admission failed")};
        let targets=target_plan(windows.as_deref_mut(),Some(aluminos_derp::path_targets::Mutation::Remove(path))).map_err(|error|match error{aluminos_derp::Error::Capacity=>Error::Capacity,_=>Error::State})?;
        let bytes=crate::file_transfer::removed(path).map_err(|_|Error::Capacity)?;let events=self.prepare_events(&bytes)?;
        let library=&mut self.library;
        let result=target_transaction(windows,targets,&mut self.preferences,Some(update),||match crate::file_mutation::dispatch(library,create,request){Ok(reply)if(200..300).contains(&reply.status)=>Ok(reply),Ok(reply)=>Err(WireFailure::Response(reply)),Err(error)=>Err(WireFailure::Error(error))});
        match result{Ok(reply)=>{self.events.extend(events);Ok(reply)},Err(MutationError::Stale)=>failure(409,"Native metadata changed before deletion"),Err(MutationError::Operation(WireFailure::Response(reply)))=>Ok(reply),Err(MutationError::Operation(WireFailure::Error(error)))=>Err(match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State})}
    }
    // Pending event slots and every stream's immutable bytes are admitted
    // before namespace publication, with no callback/yield spanning commit.
    fn prepare_events(&mut self,bytes:&[u8])->Result<Vec<Event>,Error>{
        self.events.try_reserve(self.streams.len()).map_err(|_|Error::Capacity)?;
        let mut events=Vec::new();events.try_reserve_exact(self.streams.len()).map_err(|_|Error::Capacity)?;
        for key in &self.streams{
            let mut copy=Vec::new();copy.try_reserve_exact(bytes.len()).map_err(|_|Error::Capacity)?;copy.extend_from_slice(bytes);
            events.push(Event{key:*key,bytes:Some(copy),queued:0});
        }Ok(events)
    }
    fn flush_events(&mut self){
        for index in 0..self.events.len(){
            let key=self.events[index].key;
            // Never let a later mutation overtake a blocked event on its stream.
            if self.events[..index].iter().any(|event|event.key==key&&event.bytes.is_some()){continue;}
            if let Some(bytes)=self.events[index].bytes.take(){
                // Nonempty Vec identity stays unique while Ledger/Delivery owns
                // it. Retain bookkeeping until the matching Body's actual ACK,
                // including return_delivery retries, not merely queue insertion.
                self.events[index].queued=bytes.as_ptr() as usize;
                if let Err(bytes)=self.ledger.push(key,bytes){self.events[index].bytes=Some(bytes);self.events[index].queued=0;}
            }
        }
    }
    fn advance_job(&mut self,mut windows:Option<&mut aluminos_derp::Windows>){
        if self.generation.is_none(){return;}
        let Some(execute)=self.execute else{return;};
        use aluminos_derp::{file_jobs::{Status,Error as JobError,Outcome},native_backend::BackendError};
        let Some(id)=self.jobs.records().iter().find(|job|matches!(job.status(),Status::Queued|Status::Running)).map(|job|job.id())else{return;};
        let step=match self.jobs.prepare_step(&mut self.library){
            Ok(Some(step))=>step,Ok(None)=>return,
            Err(error)=>{let error=match error{JobError::Backend(error)=>error,JobError::Capacity=>BackendError::Capacity,JobError::Exhausted=>BackendError::Exhausted,_=>BackendError::Path};let _=self.jobs.fail_current(id,error);return;},
        };
        let update=match self.metadata_plan(step.source(),step.destination(),step.mode(),step.replacing()){
            Ok(update)=>update,Err(error)=>{let error=match error{aluminos_derp::Error::Capacity=>BackendError::Capacity,aluminos_derp::Error::Exhausted=>BackendError::Exhausted,_=>BackendError::Path};let _=self.jobs.fail_current(id,error);return;},
        };
        let change=if step.mode()==aluminos_filesystem::TransferMode::Move{Some(aluminos_derp::path_targets::Mutation::Move{source:step.source(),destination:step.destination(),replace:step.replacing()})}else if step.replacing(){Some(aluminos_derp::path_targets::Mutation::Remove(step.destination()))}else{None};
        let targets=match target_plan(windows.as_deref_mut(),change){Ok(targets)=>targets,Err(error)=>{let error=if error==aluminos_derp::Error::Capacity{BackendError::Capacity}else{BackendError::Path};let _=self.jobs.fail_current(id,error);return;}};
        let events=match crate::file_transfer::events(step.source(),step.destination(),step.mode()).map_err(|_|Error::Capacity).and_then(|bytes|self.prepare_events(&bytes)){
            Ok(events)=>events,Err(_)=>{let _=self.jobs.fail_current(id,BackendError::Capacity);return;},
        };
        let jobs=&mut self.jobs;let library=&mut self.library;
        // Failed native items already own their progress/error record; they
        // must not publish the prepared path preference mutation or events.
        let result=target_transaction(windows,targets,&mut self.preferences,update,||match execute(jobs,library,step){Ok(Outcome::Committed)=>Ok(()),Ok(Outcome::Failed(error))=>Err(JobError::Backend(error)),Err(error)=>Err(error)});
        if result.is_ok(){self.events.extend(events);}
    }
    pub fn pause_response(&mut self,key:Key,paused:bool)->bool{self.ledger.pause_response(key,paused)}
    pub fn cancel(&mut self,key:Key)->bool{self.ledger.cancel(key)}
    fn publish_revision(&mut self){
        if !self.events.is_empty(){return;}
        let revision=(self.library.revision(),self.preferences.revision());if self.revision==revision{return;}self.revision=revision;
        for key in &self.streams{
            let mut bytes=Vec::new();let message=b"data: {\"type\":\"resync-required\"}\n\n";
            // Failure closes the stream: reconnect re-reads native state. It
            // never silently drops the only mutation invalidation while online.
            if bytes.try_reserve_exact(message.len()).is_err(){self.ledger.cancel(*key);continue;}
            bytes.extend_from_slice(message);if self.ledger.push(*key,bytes).is_err(){self.ledger.cancel(*key);}
        }
    }
    fn fill_readers(&mut self){
        for reader in &mut self.readers{
            if reader.done||!self.ledger.wants_chunk(reader.key){continue;}
            if reader.offset==reader.end{reader.done=true;if self.ledger.finish(reader.key).is_err(){self.ledger.fail(reader.key,TerminalFailure::Storage);}continue;}
            // Scheduling batch size, never a file/resource quota. One chunk is
            // retained per request until its real callback/destructor ACK.
            let length=(reader.end-reader.offset).min(65536)as usize;let mut bytes=Vec::new();
            if bytes.try_reserve_exact(length).is_err(){reader.done=true;self.ledger.fail(reader.key,TerminalFailure::Capacity);continue;}
            bytes.resize(length,0);let mut copied=0;
            while copied<length{
                match reader.file.read(reader.offset+copied as u64,&mut bytes[copied..]){
                    Ok(count)if count!=0&&count<=length-copied=>copied+=count,
                    _=>{reader.done=true;self.ledger.fail(reader.key,TerminalFailure::Storage);break;}
                }
            }
            if reader.done{continue;}
            if self.ledger.push(reader.key,bytes).is_err(){reader.done=true;self.ledger.fail(reader.key,TerminalFailure::Capacity);continue;}
            reader.offset+=length as u64;
            if reader.offset==reader.end{reader.done=true;if self.ledger.finish(reader.key).is_err(){self.ledger.fail(reader.key,TerminalFailure::Storage);}}
        }
    }
    pub fn take(&mut self)->Result<Option<Delivery>,Error>{self.windows_admission(None)?;self.advance_job(None);self.take_without_mutations()}
    pub fn take_with_windows(&mut self,windows:&mut aluminos_derp::Windows)->Result<Option<Delivery>,Error>{self.windows_admission(Some(windows))?;self.advance_job(Some(windows));self.take_without_mutations()}
    /// Drain existing ownership even when target policy cannot be borrowed or
    /// the executor has stopped. Never prepare/execute a namespace operation.
    pub fn take_without_mutations(&mut self)->Result<Option<Delivery>,Error>{self.flush_events();self.publish_revision();self.fill_readers();self.ledger.take().map_err(|_|Error::Capacity)}
    pub fn decision(&self,delivery:&Delivery)->Decision{self.ledger.decision(delivery)}
    pub fn complete(&mut self,delivery:Delivery)->Result<(),Delivery>{
        let key=delivery.key();let terminal=matches!(delivery.output(),Output::Finish);
        let body=match delivery.output(){Output::Body(bytes)=>Some(bytes.as_ptr() as usize),_=>None};
        self.ledger.complete(delivery)?;
        if let Some(pointer)=body{self.events.retain(|event|!(event.key==key&&event.bytes.is_none()&&event.queued==pointer));}
        if terminal{self.events.retain(|event|event.key!=key);self.streams.retain(|stream|*stream!=key);self.readers.retain(|reader|reader.key!=key);}Ok(())
    }
    pub fn return_delivery(&mut self,delivery:Delivery)->Result<(),Delivery>{self.ledger.return_delivery(delivery)}
}

impl<F:AtomicReplace+ReadSnapshot+aluminos_filesystem::AtomicCreate> Route<F>{
    /// Explicitly install the real atomic creation operation. No substitute
    /// truncate/write path is offered by a backend lacking this capability.
    pub fn with_file_creation(mut self)->Self{self.create=Some(|library,path,content|library.create_text(path,content));self}
}

impl<F:AtomicReplace+ReadSnapshot+aluminos_filesystem::AtomicTransfer> Route<F>{
    /// Install only a real atomic tree-transfer capability. No truncate/copy
    /// fallback exposes partially published destination files.
    pub fn with_file_transfer(mut self)->Self{self.transfer=Some(|library,source,destination,mode,replace|library.transfer_entry(source,destination,mode,replace));self.execute=Some(|jobs,library,step|jobs.execute(library,step));self}
}
