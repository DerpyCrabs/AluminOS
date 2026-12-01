//! Exclusive USB NIC discovery. Device generations are scoped by controller owner.
use alloc::vec::Vec;
use aluminos_net::{Error,MacAddress,NetworkDevice};
use crate::controller::DeviceId;
use super::channel::Client;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Owner(u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Key{pub owner:Owner,pub device:DeviceId}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Descriptor{pub key:Key,pub mac:MacAddress,pub available:bool}
struct Entry{key:Key,mac:MacAddress,client:Option<Client>}
struct State{next:u64,entries:Vec<Entry>}
pub struct Directory{state:spin::Mutex<State>}
impl Directory{
    pub const fn new()->Self{Self{state:spin::Mutex::new(State{next:1,entries:Vec::new()})}}
    pub fn register(&self)->Result<Owner,Error>{let mut s=self.state.lock();let owner=Owner(s.next);s.next=s.next.checked_add(1).ok_or(Error::Device)?;Ok(owner)}
    pub fn publish(&self,owner:Owner,device:DeviceId,client:Client)->Result<(),Error>{
        let mut s=self.state.lock();let key=Key{owner,device};
        if s.entries.iter().any(|e|e.key==key){return Err(Error::Busy);}
        s.entries.try_reserve(1).map_err(|_| Error::Busy)?;
        s.entries.push(Entry{key,mac:client.mac_address(),client:Some(client)});Ok(())
    }
    pub fn list(&self)->Vec<Descriptor>{self.state.lock().entries.iter().map(|e|Descriptor{key:e.key,mac:e.mac,available:e.client.is_some()}).collect()}
    pub fn claim(&self,key:Key)->Result<Client,Error>{self.state.lock().entries.iter_mut().find(|e|e.key==key).ok_or(Error::Device)?.client.take().ok_or(Error::Busy)}
    /// The controller service closes removed sessions before withdrawing their
    /// discovery entries. Already claimed clients observe that channel closure.
    /// Unclaimed clients are dropped outside the directory lock: their request
    /// and completion notifiers may reenter discovery.
    pub fn retain(&self,owner:Owner,devices:&[DeviceId])->bool{
        let mut changed = false;
        loop {
            let removed = {
                let mut state = self.state.lock();
                let index = state.entries.iter().position(|entry|
                    entry.key.owner == owner && !devices.contains(&entry.key.device));
                index.map(|i| state.entries.remove(i))
            };
            let Some(entry) = removed else { return changed };
            changed = true;
            drop(entry);
        }
    }
    pub fn withdraw(&self,owner:Owner)->bool{self.retain(owner,&[])}
}
impl Default for Directory{fn default()->Self{Self::new()}}
