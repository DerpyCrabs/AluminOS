//! One logical block request, advanced one transport receipt at a time.
use super::*;
use crate::bot::{OwnedData,Reply,Status};
#[derive(Clone,Copy,PartialEq,Eq)]enum Phase {Read,Write,Flush,Sense}
pub(super) struct Active {
    pub id:DeviceId,pub channel:Arc<Channel>,pub protocol:Protocol,
    request:Request,lun:u8,capacity:scsi::Capacity,consumed:usize,output:Vec<u8>,phase:Phase,
}
impl Active {
    pub fn new(id:DeviceId,lun:&Lun,protocol:Protocol,request:Request)->Self{
        Self{id,channel:lun.channel.clone(),protocol,request,lun:lun.disk.lun,capacity:lun.disk.capacity,consumed:0,output:Vec::new(),phase:Phase::Read}
    }
    fn issue<B:Bus>(&mut self,c:&mut Controller<B>,cdb:&[u8],data:OwnedData,phase:Phase)->Result<(),Error>{
        let mut t=c.storage_transport(self.id).map_err(map_usb)?;
        self.protocol.start(&mut t,self.lun,cdb,data).map_err(map_usb)?;self.phase=phase;Ok(())
    }
    pub fn begin<B:Bus>(&mut self,c:&mut Controller<B>)->Result<(),Error>{
        if matches!(self.request,Request::Flush){return self.issue(c,&[0x35,0,0,0,0,0,0,0,0,0],OwnedData::None,Phase::Flush);}
        if matches!(self.request,Request::Read{..}) {self.output.try_reserve_exact(self.length()).map_err(|_|Error::Resources)?;}
        self.next_block(c)
    }
    fn sector(&self)->u64{match self.request {Request::Read{sector,..}|Request::Write{sector,..}=>sector,Request::Flush=>0}}
    fn length(&self)->usize{match &self.request{Request::Read{sectors,..}=>*sectors as usize*512,Request::Write{bytes,..}=>bytes.len(),Request::Flush=>0}}
    fn range(&self)->(u64,usize,usize){
        let size=self.capacity.block_bytes as usize;let scale=(size/512) as u64;
        let position=self.sector()+self.consumed as u64/512;let offset=(position%scale) as usize*512;
        (position/scale,offset,(size-offset).min(self.length()-self.consumed))
    }
    fn next_block<B:Bus>(&mut self,c:&mut Controller<B>)->Result<(),Error>{
        let (lba,offset,count)=self.range();let size=self.capacity.block_bytes as usize;
        if let Request::Write{bytes,..}=&self.request {if offset==0 && count==size {
            let data=OwnedData::Out(bytes[self.consumed..self.consumed+count].to_vec());
            let cdb=self.capacity.command(true,lba,size).map_err(map_scsi)?;
            return self.issue(c,&cdb,data,Phase::Write);
        }}
        let cdb=self.capacity.command(false,lba,size).map_err(map_scsi)?;
        self.issue(c,&cdb,OwnedData::In(alloc::vec![0;size]),Phase::Read)
    }
    pub fn advance<B:Bus>(&mut self,c:&mut Controller<B>)->Result<Option<Completion>,Error>{
        let reply={let mut t=c.storage_transport(self.id).map_err(map_usb)?;self.protocol.poll(&mut t).map_err(map_usb)?};
        let Some(Reply{completion,data})=reply else{return Ok(None);};
        if self.phase==Phase::Sense {
            // Consume CHECK CONDITION via the same REQUEST SENSE contract as
            // synchronous SCSI. BlockDevice exposes a device error, not sense.
            if completion.status!=Status::Passed{return Err(Error::Device);}
            let OwnedData::In(bytes)=data else{return Err(Error::Device);};
            let n=completion.processed as usize;
            if n>bytes.len(){return Err(Error::Device);}
            scsi::Sense::parse(&bytes[..n]).map_err(map_scsi)?;return Err(Error::Device);
        }
        if completion.status==Status::Failed {
            self.issue(c,&[3,0,0,0,252,0],OwnedData::In(alloc::vec![0;252]),Phase::Sense)?;
            return Ok(None);
        }
        let size=self.capacity.block_bytes as usize;
        let expected=if self.phase==Phase::Flush{0}else{size};
        if completion.processed as usize!=expected{return Err(Error::Device);}
        if self.phase==Phase::Flush{return Ok(Some(Completion::Flush));}
        let (lba,offset,count)=self.range();
        if self.phase==Phase::Read {
            let OwnedData::In(mut bytes)=data else{return Err(Error::Device);};
            if bytes.len()!=size{return Err(Error::Device);}
            if let Request::Write{bytes:source,..}=&self.request {
                bytes[offset..offset+count].copy_from_slice(&source[self.consumed..self.consumed+count]);
                let cdb=self.capacity.command(true,lba,size).map_err(map_scsi)?;
                self.issue(c,&cdb,OwnedData::Out(bytes),Phase::Write)?;return Ok(None);
            }
            self.output.extend_from_slice(&bytes[offset..offset+count]);
        }
        self.consumed+=count;
        if self.consumed<self.length(){self.next_block(c)?;return Ok(None);}
        if matches!(self.request,Request::Write{..}) {
            Ok(Some(Completion::Write{sector:self.sector(),sectors:(self.length()/512) as u32}))
        }else{Ok(Some(Completion::Read{sector:self.sector(),data:core::mem::take(&mut self.output).into()}))}
    }
}
