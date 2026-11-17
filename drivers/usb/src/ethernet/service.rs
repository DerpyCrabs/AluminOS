//! Generation-scoped Ethernet sessions owned beside one USB controller.
use alloc::{sync::Arc,vec::Vec};
use crate::{Result,Error,controller::{Bus,Controller,DeviceId,BulkToken}};
use super::{Interface,Mode,Notification,notification,rndis,setup::Setup,session::Session,channel::{Client,Notify}};
struct Device{id:DeviceId,interface:Interface,interrupt:Option<BulkToken>,link:Option<bool>,setup:Option<Setup>,session:Option<Session<BulkToken>>,error:Option<Error>}
pub struct Service{devices:Vec<Device>,published:Vec<(DeviceId,Client)>,notify:Arc<dyn Notify>}
impl Service{
    pub fn new(notify:Arc<dyn Notify>)->Self{Self{devices:Vec::new(),published:Vec::new(),notify}}
    pub fn take_clients(&mut self)->Vec<(DeviceId,Client)>{core::mem::take(&mut self.published)}
    pub fn links(&self)->Vec<(DeviceId,Option<bool>)>{self.devices.iter().map(|d|(d.id,d.link)).collect()}
    pub fn errors(&self)->Vec<(DeviceId,Error)>{self.devices.iter().filter_map(|d|d.error.map(|e|(d.id,e))).collect()}
    pub fn ready(&self)->bool{self.devices.iter().any(|d|d.setup.is_some() || d.session.as_ref().is_some_and(|s|s.ready() || (!s.closed() && d.interrupt.is_none())))}
    pub fn refresh<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
        let descriptors=c.ethernet_devices();let current:Vec<_>=descriptors.iter().map(|d|d.id).collect();
        let mut index=0;
        while index<self.devices.len(){
            if current.contains(&self.devices[index].id){index+=1;continue;}
            let d=&mut self.devices[index];
            d.close(c)?;
            self.devices.remove(index);
        }
        self.published.retain(|(id,_)|current.contains(id));
        for d in descriptors{if !self.devices.iter().any(|old|old.id==d.id){self.devices.push(Device{id:d.id,interface:d.interface,interrupt:None,link:None,setup:Some(Setup::new(d.interface)),session:None,error:None});}}
        Ok(())
    }
    /// One setup step or bounded session advance per device. A failed class is
    /// not rediscovered until topology supplies a new generation. Failed DMA
    /// fences propagate; callers must retain state until controller shutdown.
    pub fn advance<B:Bus>(&mut self,c:&mut Controller<B>)->Result<usize>{
        let mut work=0;
        for d in &mut self.devices{
            if let Some(setup)=&mut d.setup{
                let result=setup.advance(&mut c.storage_transport(d.id)?);work+=1;
                match result{
                    Ok(Some(ready))=>{d.link=ready.connected;let (s,client)=Session::new(ready,self.notify.clone());d.session=Some(s);d.setup=None;self.published.push((d.id,client));},
                    Ok(None)=>{},Err(e)=>{d.error=Some(e);d.setup=None;},
                }
            }else if let Some(s)=&mut d.session{
                let mut t=c.retiring_storage_transport(d.id);
                match s.advance(&mut t){Ok(n)=>work+=n,Err(e)=>{d.error=Some(e);if !s.closed(){return Err(e);}}}
                if s.closed(){d.close(c)?;}else{match d.notifications(c){Ok(n)=>work+=n,Err(e)=>{d.error=Some(e);d.close(c)?;}}}
            }
        }
        Ok(work)
    }
    pub fn deadline<B:Bus>(&self,c:&mut Controller<B>)->Result<Option<u64>>{
        let mut deadline=None;
        for d in &self.devices{if let Some(s)=&d.session{if let Some(at)=s.deadline(&c.retiring_storage_transport(d.id))?{deadline=Some(deadline.map_or(at,|old:u64|old.min(at)));}}}Ok(deadline)
    }
    pub fn close<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
        self.published.clear();let mut error=None;
        for d in &mut self.devices{d.setup=None;if let Err(e)=d.close(c){error.get_or_insert(e);}}
        if let Some(e)=error{return Err(e);}self.devices.clear();Ok(())
    }
}

impl Device{
    fn close<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
        let session=if let Some(s)=&mut self.session{s.close(&mut c.retiring_storage_transport(self.id))}else{Ok(())};
        let interrupt=if let Some(token)=self.interrupt{match c.cancel_bulk(token){Ok(())|Err(Error::Bounds)=>{self.interrupt=None;Ok(())},Err(e)=>Err(e)}}else{Ok(())};
        session?;interrupt
    }
    fn notifications<B:Bus>(&mut self,c:&mut Controller<B>)->Result<usize>{
        let Some(token)=self.interrupt else{
            self.interrupt=Some(c.submit_ethernet_receive(self.id,self.interface.notification.address,usize::from(self.interface.notification.packet).min(16))?);return Ok(0);
        };
        let mut bytes=[0;16];let Some(receipt)=c.poll_bulk(token,&mut bytes)? else{return Ok(0);};self.interrupt=None;
        if receipt.stalled{return Err(Error::Stall);}if receipt.bytes>bytes.len(){return Err(Error::Completion);}
        let bytes=&bytes[..receipt.bytes];
        match self.interface.mode{
            Mode::Cdc{..}=>{
                let message=notification(bytes)?;
                let index=match message{Notification::Connection{interface,..}|Notification::Speed{interface,..}=>interface};
                // QEMU uses its data interface; CDC devices normally identify
                // the communication interface. Other functions are never accepted.
                if index!=u16::from(self.interface.control) && index!=u16::from(self.interface.data){return Err(Error::Completion);}
                if let Notification::Connection{up,..}=message{self.link=Some(up);}
            },
            Mode::Rndis=>{
                rndis::response_available(bytes)?;let mut response=[0;1024];
                let n=super::setup::Control::control(&mut c.storage_transport(self.id)?,[0xa1,1,0,0,self.interface.control,0,0,4],&mut response)?;
                if n>response.len(){return Err(Error::Completion);}
                if n!=0 && !(n==1 && response[0]==0){self.link=Some(rndis::indication(&response[..n])?);}
            },
        }
        Ok(1)
    }
}
