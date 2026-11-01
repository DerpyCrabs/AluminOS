#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
pub mod feed;
pub mod connection;
pub mod native_backend;
pub mod file_jobs;
pub mod local;
pub mod preferences;
pub mod path_targets;
use alloc::{string::String,vec::Vec};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error { Path, Capacity, Unknown, State, Empty, Namespace, Exhausted }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind { Directory, Image, Video, Audio, Text, Reader, Pdf, Document, Other }
fn owned_string(value:&str)->Result<String,Error> {
    let mut result=String::new();result.try_reserve(value.len()).map_err(|_|Error::Capacity)?;
    result.push_str(value);Ok(result)
}
fn owned_paths(paths:&[String])->Result<Vec<String>,Error> {
    let mut result=Vec::new();result.try_reserve(paths.len()).map_err(|_|Error::Capacity)?;
    for path in paths {result.push(owned_string(path)?);}Ok(result)
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Target { pub path:String, pub kind:Kind, pub reader:bool }
impl Target {
    pub fn new(path:&str,kind:Kind,reader:bool)->Result<Self,Error> {
        Self::validate(path,kind)?;
        Ok(Self {path:owned_string(path)?,kind,reader})
    }
    fn validate(path:&str,kind:Kind)->Result<(),Error> {
        if (path.is_empty() && kind!=Kind::Directory) || path.starts_with('/') || path.chars().any(char::is_control)
            || (!path.is_empty() && path.split('/').any(|p|p.is_empty()||p=="."||p=="..")) {
            return Err(Error::Path);
        }
        Ok(())
    }
}
impl Target {
    pub fn resolved(path:&str,directory:bool,media_type:&str,reader:bool)->Result<Self,Error> {
        let kind=match (directory,media_type) {
            (true,"folder")=>Kind::Directory,(false,"image")=>Kind::Image,
            (false,"video")=>Kind::Video,(false,"audio")=>Kind::Audio,
            (false,"text")=>Kind::Text,(false,"book")=>Kind::Reader,
            (false,"pdf")=>Kind::Pdf,(false,"document")=>Kind::Document,
            (false,"other")=>Kind::Other,_=>return Err(Error::Path),
        };
        Self::new(path,kind,reader)
    }
}

pub use aluminos_desktop::shell::{AppWindowId as AppId, ViewId};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CloseToken { app:AppId, sequence:u64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Phase { Loading, Ready, Closing(CloseToken,bool), Closed }
struct Entry { id:AppId, target:Target, phase:Phase, target_current:bool }
pub struct Applications { entries:Vec<Entry>, capacity:Option<usize>, next:u64, sequence:u64, path_owner:u64 }
impl Applications {
    pub fn new(capacity:usize)->Self {Self {entries:Vec::new(),capacity:Some(capacity),next:1,sequence:1,path_owner:0}}
    pub fn memory_backed()->Self {Self {entries:Vec::new(),capacity:None,next:1,sequence:1,path_owner:0}}
    fn admit(&self)->Result<(),Error> {
        if self.capacity.is_some_and(|capacity|self.entries.iter().filter(|e|e.phase!=Phase::Closed).count()>=capacity) {return Err(Error::Capacity);}Ok(())
    }
    fn reserve_open(&mut self)->Result<(),Error> {self.admit()?;self.entries.try_reserve(1).map_err(|_|Error::Capacity)}
    fn entry(&mut self,id:AppId)->Result<&mut Entry,Error> {self.entries.iter_mut().find(|e|e.id==id).ok_or(Error::Unknown)}
    pub fn open(&mut self,target:Target)->Result<AppId,Error> {
        Target::validate(&target.path,target.kind)?;
        self.reserve_open()?;
        let id=AppId(self.next); self.next=self.next.checked_add(1).ok_or(Error::Exhausted)?;
        self.entries.push(Entry{id,target,phase:Phase::Loading,target_current:true}); Ok(id)
    }
    pub fn ready(&mut self,id:AppId)->Result<Target,Error> {
        let e=self.entry(id)?; if e.phase!=Phase::Loading||!e.target_current {return Err(Error::State);}
        let target=Target::new(&e.target.path,e.target.kind,e.target.reader)?;
        e.phase=Phase::Ready; Ok(target)
    }
    pub fn target(&self,id:AppId)->Result<&Target,Error> {self.entries.iter().find(|e|e.id==id).map(|e|&e.target).ok_or(Error::Unknown)}
    pub fn begin_close(&mut self,id:AppId)->Result<CloseToken,Error> {
        let sequence=self.sequence; self.sequence=self.sequence.checked_add(1).ok_or(Error::Exhausted)?;
        let e=self.entry(id)?; if matches!(e.phase,Phase::Closing(..)|Phase::Closed) {return Err(Error::State);}
        let token=CloseToken{app:id,sequence}; e.phase=Phase::Closing(token,e.phase==Phase::Ready); Ok(token)
    }
    pub fn finish_close(&mut self,token:CloseToken,ready:bool)->Result<bool,Error> {
        let e=self.entry(token.app)?; let Phase::Closing(expected,was_ready)=e.phase else {return Err(Error::State);};
        if expected!=token {return Err(Error::State);}
        e.phase=if ready {Phase::Closed}else if was_ready {Phase::Ready}else{Phase::Loading};
        // Explicit bounded-policy fixtures retain the client's twenty-item
        // history; the memory-backed desktop keeps history while memory permits.
        if ready {
            // Order history by the actual close, including reclosed old apps.
            let index=self.entries.iter().position(|e|e.id==token.app).unwrap();
            let closed=self.entries.remove(index);self.entries.push(closed);
            while self.capacity.is_some() && self.entries.iter().filter(|e|e.phase==Phase::Closed).count()>20 {
                let oldest=self.entries.iter().position(|e|e.phase==Phase::Closed).unwrap();
                self.entries.remove(oldest);
            }
        }
        Ok(ready)
    }
    pub fn reopen(&mut self,id:AppId)->Result<(),Error> {
        if !self.entries.iter().any(|e|e.id==id) {return Err(Error::Unknown);}
        self.admit()?;
        let e=self.entry(id)?; if e.phase!=Phase::Closed||!e.target_current {return Err(Error::State);}
        e.phase=Phase::Loading; Ok(())
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Transfer { Copy, Cut }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Files { pub namespace:String, pub paths:Vec<String>, pub transfer:Transfer, pub generation:u64 }
#[derive(Default)]
pub struct FileClipboard { files:Option<Files>, sequence:u64 }
impl FileClipboard {
    pub fn set(&mut self,namespace:&str,paths:&[String],transfer:Transfer)->Result<u64,Error> {
        if namespace.is_empty() {return Err(Error::Namespace);}
        if paths.is_empty() {return Err(Error::Empty);}
        for path in paths {Target::validate(path,Kind::Text)?;}
        let namespace=owned_string(namespace)?;let paths=owned_paths(paths)?;
        let generation=self.sequence.checked_add(1).ok_or(Error::Exhausted)?;
        self.sequence=generation;
        self.files=Some(Files {namespace,paths,transfer,generation}); Ok(generation)
    }
    pub fn read(&self,namespace:&str)->Result<&Files,Error> {
        let files=self.files.as_ref().ok_or(Error::Empty)?;
        if files.namespace!=namespace {return Err(Error::Namespace);} Ok(files)
    }
    pub fn complete(&mut self,generation:u64,success:bool) {
        if success && self.files.as_ref().is_some_and(|f|f.generation==generation&&f.transfer==Transfer::Cut) {self.files=None;}
    }
}

/// Direct native service dispatch. Foreign bindings convert JS arguments once,
/// then call these typed methods on the UI owner, outside engine/native borrows.
/// File paths name the configured host library; they are not guest file handles.
pub enum Request {
    Open(Target), Ready(AppId), BeginClose(AppId),
    FinishClose(CloseToken, bool), Reopen(AppId),
    Copy { paths:Vec<String>, transfer:Transfer }, HasFiles,
    Clipboard, CompleteTransfer { generation:u64, success:bool },
}
#[derive(Debug,PartialEq,Eq)]
pub enum Reply { Opened(AppId), Target(Target), Closing(CloseToken), Closed(bool), Files(Files), Boolean(bool), Generation(u64), Done }
pub struct Service { pub apps:Applications, clipboard:FileClipboard, namespace:String }
impl Service {
    pub fn new(capacity:usize,namespace:&str)->Result<Self,Error> {
        Self::with_apps(Applications::new(capacity),namespace)
    }
    pub fn memory_backed(namespace:&str)->Result<Self,Error> {Self::with_apps(Applications::memory_backed(),namespace)}
    fn with_apps(apps:Applications,namespace:&str)->Result<Self,Error> {
        if namespace.is_empty() || namespace.chars().any(char::is_control) {return Err(Error::Namespace);}
        Ok(Self {apps,clipboard:FileClipboard::default(),namespace:owned_string(namespace)?})
    }
    pub fn dispatch(&mut self,request:Request)->Result<Reply,Error> {
        Ok(match request {
            Request::Open(target)=>Reply::Opened(self.apps.open(target)?),
            Request::Ready(id)=>Reply::Target(self.apps.ready(id)?),
            Request::BeginClose(id)=>Reply::Closing(self.apps.begin_close(id)?),
            Request::FinishClose(token,ready)=>Reply::Closed(self.apps.finish_close(token,ready)?),
            Request::Reopen(id)=>{self.apps.reopen(id)?;Reply::Done},
            Request::Copy{paths,transfer}=>Reply::Generation(self.clipboard.set(&self.namespace,&paths,transfer)?),
            Request::HasFiles=>Reply::Boolean(self.clipboard.read(&self.namespace).is_ok()),
            Request::Clipboard=>{let files=self.clipboard.read(&self.namespace)?;Reply::Files(Files {
                namespace:owned_string(&files.namespace)?,paths:owned_paths(&files.paths)?,transfer:files.transfer,generation:files.generation})},
            Request::CompleteTransfer{generation,success}=>{self.clipboard.complete(generation,success);Reply::Done},
        })
    }
}

/// The shell Registry is the sole window/view identity and geometry backend.
/// Policy phases record the app's loading/flush protocol, not another window.
pub struct Windows { service:Service }
#[derive(Clone,Copy)]
pub struct WindowClose { policy:CloseToken, shell:aluminos_desktop::shell::CloseToken }
impl Windows {
    pub fn namespace(&self)->&str { &self.service.namespace }
    pub fn new(capacity:usize,namespace:&str)->Result<Self,Error> {
        Ok(Self {service:Service::new(capacity,namespace)?})
    }
    pub fn memory_backed(namespace:&str)->Result<Self,Error> {Ok(Self {service:Service::memory_backed(namespace)?})}
    pub fn open(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,target:Target,bounds:aluminos_scene::Rect)->Result<AppId,Error> {
        Target::validate(&target.path,target.kind)?;
        self.service.apps.reserve_open()?;
        let id=registry.create(desktop,aluminos_desktop::shell::WindowRole::Application,bounds,aluminos_scene::Color::rgba(255,255,255,255)).map_err(|_|Error::State)?;
        self.service.apps.entries.push(Entry{id,target,phase:Phase::Loading,target_current:true});
        Ok(id)
    }
    pub fn view(&self,registry:&aluminos_desktop::shell::Registry,id:AppId)->Option<ViewId> {self.service.apps.target(id).ok()?;registry.view(id)}
    pub fn app_for_view(&self,registry:&aluminos_desktop::shell::Registry,view:ViewId)->Result<AppId,Error> {
        let id=registry.app_for_view(view).ok_or(Error::Unknown)?;
        self.service.apps.target(id)?;Ok(id)
    }
    pub fn ready(&mut self,registry:&aluminos_desktop::shell::Registry,view:ViewId)->Result<Target,Error> {
        let id=self.app_for_view(registry,view)?;self.service.apps.ready(id)
    }
    pub fn target(&self,registry:&aluminos_desktop::shell::Registry,view:ViewId)->Result<&Target,Error> {
        let id=self.app_for_view(registry,view)?;self.service.apps.target(id)
    }
    pub fn focus(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,id:AppId)->Result<(),Error> {
        registry.focus(desktop,id).map_err(|_|Error::State)
    }
    pub fn begin_close(&mut self,registry:&mut aluminos_desktop::shell::Registry,view:ViewId)->Result<WindowClose,Error> {
        let id=self.app_for_view(registry,view)?;
        let policy=self.service.apps.begin_close(id)?;
        match registry.begin_close(id) {
            Ok(shell)=>Ok(WindowClose{policy,shell}),
            Err(_)=>{self.service.apps.finish_close(policy,false)?;Err(Error::State)}
        }
    }
    /// Caller stops the engine view after successful async flush and before
    /// ready=true. A veto keeps both the retained window and prior app phase.
    pub fn finish_close(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,token:WindowClose,ready:bool)->Result<bool,Error> {
        let phase=self.service.apps.entry(token.policy.app)?.phase;
        if !matches!(phase,Phase::Closing(expected,_) if expected==token.policy) {return Err(Error::State);}
        registry.finish_close(desktop,token.shell,ready).map_err(|_|Error::State)?;
        self.service.apps.finish_close(token.policy,ready)
    }
    /// Closed launch policy; invalidated history cannot admit another view.
    pub fn closed_target(&self,id:AppId)->Result<&Target,Error> {
        let entry=self.service.apps.entries.iter().find(|entry|entry.id==id).ok_or(Error::Unknown)?;
        if entry.phase!=Phase::Closed||!entry.target_current {return Err(Error::State);}
        Ok(&entry.target)
    }
    pub fn reopen(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,id:AppId)->Result<ViewId,Error> {
        let entry=self.service.apps.entry(id)?;if entry.phase!=Phase::Closed||!entry.target_current {return Err(Error::State);}
        self.service.apps.admit()?;
        let view=registry.reopen(desktop,id).map_err(|_|Error::State)?;
        self.service.apps.entry(id)?.phase=Phase::Loading;
        Ok(view)
    }
}

impl Windows {
    /// Native file clipboard operations share the same view-lifetime admission.
    pub fn copy(&mut self,registry:&aluminos_desktop::shell::Registry,view:ViewId,paths:Vec<String>,cut:bool)->Result<(),Error> {
        self.app_for_view(registry,view)?;
        self.service.dispatch(Request::Copy{paths,transfer:if cut {Transfer::Cut}else{Transfer::Copy}})?;
        Ok(())
    }
    pub fn has_files(&self,registry:&aluminos_desktop::shell::Registry,view:ViewId)->Result<bool,Error> {
        self.app_for_view(registry,view)?;
        Ok(self.service.clipboard.read(&self.service.namespace).is_ok())
    }
}

pub mod associations;

/// The image factory reports this only from its actual construction lifetime.
/// Draining is not proof of callback/paint quiescence.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ProducerState { NeverStarted, Running, Draining }
impl Windows {
    /// Roll back a window allocated before a factory rejected construction.
    /// The image must prove NeverStarted; a merely closed/draining producer must
    /// instead use the queued stop and verified completion protocol.
    pub fn abort_unpublished(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,id:AppId,producer:ProducerState)->Result<(),Error> {
        if producer!=ProducerState::NeverStarted || self.service.apps.entry(id)?.phase!=Phase::Loading {return Err(Error::State);}
        let token=registry.begin_close(id).map_err(|_|Error::State)?;
        registry.finish_close(desktop,token,true).map_err(|_|Error::State)?;
        self.service.apps.entries.retain(|e|e.id!=id);
        Ok(())
    }
}

impl Windows {
    pub fn last_closed(&self)->Option<AppId> {
        self.service.apps.entries.iter().rev().find(|e|e.phase==Phase::Closed&&e.target_current).map(|e|e.id)
    }
    /// Failed reopen retains its target/history and consumes the attempted view.
    /// Only an explicit no-producer factory result authorizes immediate rollback.
    pub fn abort_unpublished_reopen(&mut self,desktop:&mut aluminos_desktop::Desktop,registry:&mut aluminos_desktop::shell::Registry,id:AppId,producer:ProducerState)->Result<(),Error> {
        if producer!=ProducerState::NeverStarted || self.service.apps.entry(id)?.phase!=Phase::Loading {return Err(Error::State);}
        let view=self.view(registry,id).ok_or(Error::State)?;
        let close=self.begin_close(registry,view)?;
        self.finish_close(desktop,registry,close,true)?;Ok(())
    }
}

impl Windows {
    /// Borrow only during a synchronous native service call; never across JS.
    pub fn file_clipboard(&self,registry:&aluminos_desktop::shell::Registry,view:ViewId)->Result<&Files,Error> {
        self.app_for_view(registry,view)?;
        self.service.clipboard.read(&self.service.namespace)
    }
    pub fn complete_file_transfer(&mut self,registry:&aluminos_desktop::shell::Registry,view:ViewId,generation:u64,success:bool)->Result<(),Error> {
        self.app_for_view(registry,view)?;
        if generation==0 {return Err(Error::State);}
        // A late completed transfer must never clear a replacement clipboard.
        self.service.clipboard.complete(generation,success);Ok(())
    }
}
