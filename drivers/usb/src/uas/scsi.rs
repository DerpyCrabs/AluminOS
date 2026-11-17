//! Synchronous discovery adapter over the same owned scheduler used by runtime
//! requests. Never lends a caller's buffer to USB DMA or replays a failed CDB.
use alloc::vec::Vec;
use super::{Device,Transport};
use crate::{bot::{Data,OwnedData,Completion,Status},scsi,Error,Result};
pub struct Commands<'a,T:Transport> {
    device:&'a mut Device<T::Token>,transport:&'a mut T,sense:Option<(u8,Vec<u8>)>,
}
impl<'a,T:Transport> Commands<'a,T> {
    pub fn new(device:&'a mut Device<T::Token>,transport:&'a mut T)->Self{Self{device,transport,sense:None}}
}
impl<T:Transport> scsi::Commands for Commands<'_,T> {
    fn execute(&mut self,lun:u8,cdb:&[u8],data:Data<'_>)->Result<Completion>{
        self.sense=None;
        let owned=match &data{Data::None=>OwnedData::None,Data::In(b)=>OwnedData::In(alloc::vec![0;b.len()]),Data::Out(b)=>OwnedData::Out(b.to_vec())};
        let ticket=self.device.start(self.transport,lun,cdb,owned)?;
        // Discovery is bounded like the existing BOT discovery path. Runtime
        // owners use Device::poll/deadline and park instead of this adapter.
        let result=(||{
            for _ in 0..2_000_000 {
                let Some(reply)=self.device.poll(self.transport,ticket)? else{core::hint::spin_loop();continue;};
                if reply.qualifier!=0{return Err(Error::Completion);}
                let status=match reply.status{0=>Status::Passed,2=>Status::Failed,_=>return Err(Error::Completion)};
                if status==Status::Failed{self.sense=Some((lun,reply.sense));}
                if status==Status::Passed {
                    if let Data::In(output)=data {
                        let OwnedData::In(bytes)=reply.data else{return Err(Error::Completion);};
                        if reply.processed>output.len() || reply.processed>bytes.len(){return Err(Error::Completion);}
                        output[..reply.processed].copy_from_slice(&bytes[..reply.processed]);
                    }
                }
                return Ok(Completion{status,processed:reply.processed as u32});
            }Err(Error::Timeout)
        })();
        if result.is_err(){self.device.cancel_all(self.transport)?;}
        result
    }
    fn sense(&mut self,lun:u8)->scsi::Result<scsi::Sense>{
        let (owner,bytes)=self.sense.take().ok_or(scsi::Error::Malformed)?;
        if owner!=lun{return Err(scsi::Error::Malformed);}scsi::Sense::parse(&bytes)
    }
}
