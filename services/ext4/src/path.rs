#![forbid(unsafe_code)]
//! Canonical input paths with shared asynchronous symlink resolution.
//! Directory and symlink targets are resolved without synchronous I/O loops.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use crate::{Error,InspectFile,FileEvent};
use crate::file::resolve::Resolve;
enum State<D:BlockDevice> {Mount(InspectFile<D>), Resolve(Resolve<D>), File(InspectFile<D>), Terminal}
pub struct InspectPath<D:BlockDevice> {state:State<D>,path:Vec<u8>}
impl<D:BlockDevice> InspectPath<D> {
    pub fn start(device:D,path:&str)->Result<Self,Error> {
        let owned=prepare(path)?;
        Ok(Self{state:State::Mount(InspectFile::directory(device,2)?),path:owned})
    }
    fn poll_open(&mut self)->Result<Option<crate::ReadHandle<D>>,Error> {
        match core::mem::replace(&mut self.state,State::Terminal) {
            State::File(mut file)=>{
                let result=file.poll_open()?;
                if result.is_none(){self.state=State::File(file);}
                Ok(result)
            },
            other=>{
                self.state=other;
                if self.poll()?.is_some(){return Err(Error::State);}
                Ok(None)
            },
        }
    }
    /// Each call advances one outer path stage. Resolution consumes up to eight
    /// ready phase transitions (at most four completions per nested inode poll)
    /// and returns immediately when a nested operation remains pending.
    pub fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        match core::mem::replace(&mut self.state,State::Terminal) {
            State::Mount(mut mount)=>{
                if let Some((d,r,inode,s))=mount.poll_resolve_root()?{self.state=State::Resolve(Resolve::from_root(d,r,inode,s,core::mem::take(&mut self.path)));}else{self.state=State::Mount(mount);}Ok(None)
            },
            State::Resolve(mut resolve)=>{
                if let Some((d,r,inode))=resolve.poll(None,&mut crate::file::lookup_cache::LookupCache::default())?{self.state=State::File(InspectFile::resolved(d,r,inode,Vec::new(),false)?);}else{self.state=State::Resolve(resolve);}Ok(None)
            },
            State::File(mut file)=>{
                let event=file.poll()?;
                if !matches!(event,Some(FileEvent::End)){self.state=State::File(file);}
                Ok(event)
            },
            State::Terminal=>Err(Error::State),
        }
    }
}

/// Resolves and validates a regular file before publishing its exclusive handle.
/// Each poll acquires at most one completion; no synchronous I/O bridge.
pub struct OpenPath<D:BlockDevice> {inner:InspectPath<D>}
impl<D:BlockDevice> OpenPath<D> {
    pub fn start(device:D,path:&str)->Result<Self,Error> {Ok(Self{inner:InspectPath::start(device,path)?})}
    pub fn poll(&mut self)->Result<Option<crate::ReadHandle<D>>,Error> {self.inner.poll_open()}
}

pub(crate) fn prepare(path:&str)->Result<Vec<u8>,Error> {
    // A bounded canonical absolute UTF-8 file path, as in Filesystem.
    if !path.starts_with('/') || path.len()>4096 {return Err(Error::Unsupported);}
    for component in path[1..].split('/') {
        if component.is_empty() || component.len()>255 || component=="." || component==".." || component.as_bytes().contains(&0) {return Err(Error::Unsupported);}
    }
    let mut owned=Vec::new();owned.try_reserve_exact(path.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
    owned.extend_from_slice(path.as_bytes());
    Ok(owned)
}

/// Relative capability lookup permits dot components; resolution validates every
/// traversed inode. Absolute paths belong to the separate root-based operation.
pub(crate) fn prepare_relative(path:&str)->Result<Vec<u8>,Error>{
    if path.is_empty()||path.starts_with('/')||path.len()>4096{return Err(Error::Unsupported)}
    for component in path.split('/'){
        if component.is_empty()||component.len()>255||component.as_bytes().contains(&0){return Err(Error::Unsupported)}
    }
    let mut owned=Vec::new();owned.try_reserve_exact(path.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
    owned.extend_from_slice(path.as_bytes());Ok(owned)
}
