//! Canonical path traversal using the filesystem service's path convention.
//! This poll-driven qualification API does not emulate synchronous Filesystem
//! calls with a spin loop, and does not yet follow symlinks or publish handles.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use crate::{Error,InspectDirectory,InspectFile,FileEvent};
enum State<D:BlockDevice> {Lookup(InspectDirectory<D>), File(InspectFile<D>), Terminal}
pub struct InspectPath<D:BlockDevice> {state:State<D>,path:Vec<u8>,next:usize}
impl<D:BlockDevice> InspectPath<D> {
    pub fn start(device:D,path:&str)->Result<Self,Error> {
        let owned=prepare(path)?;
        let end=owned[1..].iter().position(|&b|b==b'/').map_or(owned.len(),|n|n+1);
        let lookup=InspectDirectory::start(device,2,&owned[1..end])?;
        Ok(Self{state:State::Lookup(lookup),path:owned,next:end})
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
    /// Each call polls at most one device completion. Changing path components
    /// may submit the next inode request but never waits for its completion.
    pub fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        match core::mem::replace(&mut self.state,State::Terminal) {
            State::Lookup(mut lookup)=>{
                match lookup.poll()? {
                    None=>self.state=State::Lookup(lookup),
                    Some(_)=>{
                        if self.next==self.path.len() {self.state=State::File(lookup.open_file()?);}
                        else {
                            let start=self.next+1;
                            let end=self.path[start..].iter().position(|&b|b==b'/').map_or(self.path.len(),|n|start+n);
                            self.state=State::Lookup(lookup.next_directory(&self.path[start..end])?);self.next=end;
                        }
                    }
                }
                Ok(None)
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
