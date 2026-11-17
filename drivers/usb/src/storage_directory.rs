//! Discovery and exclusive client transfer without exposing a controller or DMA.
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Error,Geometry};
use crate::{controller::DeviceId,storage_service::Client};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Owner(u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Key {pub owner:Owner,pub device:DeviceId,pub lun:u8}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Descriptor {pub key:Key,pub geometry:Geometry,pub available:bool}
struct Entry {key:Key,geometry:Geometry,client:Option<Client>}
struct State {next:u64,entries:Vec<Entry>}
pub struct Directory {state:spin::Mutex<State>}
impl Directory {
    pub const fn new()->Self {Self{state:spin::Mutex::new(State{next:1,entries:Vec::new()})}}
    pub fn register(&self)->Result<Owner,Error> {
        let mut s=self.state.lock();let owner=Owner(s.next);
        s.next=s.next.checked_add(1).ok_or(Error::Resources)?;Ok(owner)
    }
    pub fn publish(&self,owner:Owner,device:DeviceId,lun:u8,client:Client)->Result<(),Error> {
        let mut s=self.state.lock();let key=Key{owner,device,lun};
        if s.entries.iter().any(|e|e.key==key){return Err(Error::Busy);}
        s.entries.push(Entry{key,geometry:client.geometry(),client:Some(client)});Ok(())
    }
    pub fn list(&self)->Vec<Descriptor> {
        self.state.lock().entries.iter().map(|e|Descriptor{key:e.key,geometry:e.geometry,available:e.client.is_some()}).collect()
    }
    pub fn claim(&self,key:Key)->Result<Client,Error> {
        self.state.lock().entries.iter_mut().find(|e|e.key==key).ok_or(Error::Device)?.client.take().ok_or(Error::Busy)
    }
    /// The storage owner closes removed channels before withdrawing discovery.
    /// Claimed clients retain their own channels and can observe disconnection.
    pub fn retain(&self,owner:Owner,devices:&[DeviceId])->bool {
        let mut s=self.state.lock();let before=s.entries.len();
        s.entries.retain(|e|e.key.owner!=owner || devices.contains(&e.key.device));before!=s.entries.len()
    }
    pub fn withdraw(&self,owner:Owner)->bool {self.retain(owner,&[])}
}
impl Default for Directory {fn default()->Self {Self::new()}}
