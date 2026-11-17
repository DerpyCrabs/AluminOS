//! One PCM session per enumerated generation, owned beside its controller.
use alloc::{sync::Arc,vec::Vec};
use crate::{Result,Error,controller::{Bus,Controller,DeviceId}};
use super::session::{Session,Client,Notify};
struct Device{id:DeviceId,session:Session,error:Option<Error>}
pub struct Service{devices:Vec<Device>,published:Vec<(DeviceId,Client)>,notify:Arc<dyn Notify>}
impl Service{
 pub fn new(notify:Arc<dyn Notify>)->Self{Self{devices:Vec::new(),published:Vec::new(),notify}}
 pub fn take_clients(&mut self)->Vec<(DeviceId,Client)>{core::mem::take(&mut self.published)}
 pub fn devices(&self)->Vec<DeviceId>{self.devices.iter().filter(|d|!d.session.closed()).map(|d|d.id).collect()}
 pub fn errors(&self)->Vec<(DeviceId,Error)>{self.devices.iter().filter_map(|d|d.error.map(|e|(d.id,e))).collect()}
 pub fn ready(&self)->bool{self.devices.iter().any(|d|d.session.ready())}
 pub fn deadline(&self)->Option<u64>{self.devices.iter().filter_map(|d|d.session.deadline()).min()}
 pub fn refresh<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
  let descriptors=c.audio_devices();let current:Vec<_>=descriptors.iter().map(|d|d.id).collect();
  let mut index=0;
  while index<self.devices.len(){
   if current.contains(&self.devices[index].id){index+=1;continue;}
   self.devices[index].session.close(c)?;self.devices.remove(index);
  }
  self.published.retain(|(id,_)|current.contains(id));
  for device in descriptors{if !self.devices.iter().any(|d|d.id==device.id){
   let (session,client)=Session::new(device,self.notify.clone())?;
   self.devices.push(Device{id:device.id,session,error:None});self.published.push((device.id,client));
  }}Ok(())
 }
 /// A fenced class failure closes its client without restarting that generation.
 /// Failed cancellation propagates and retains the session until controller halt.
 pub fn advance<B:Bus>(&mut self,c:&mut Controller<B>)->Result<usize>{
  let mut work=0;
  for d in &mut self.devices{match d.session.advance(c){Ok(n)=>work+=n,Err(e)=>{d.error=Some(e);if !d.session.closed(){return Err(e);}}}}
  self.published.retain(|(id,_)|self.devices.iter().any(|d|d.id==*id && !d.session.closed()));Ok(work)
 }
 pub fn close<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
  self.published.clear();let mut error=None;
  for d in &mut self.devices{if let Err(e)=d.session.close(c){error.get_or_insert(e);}}
  if let Some(e)=error{return Err(e);}self.devices.clear();Ok(())
 }
}
