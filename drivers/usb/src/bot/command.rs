//! One BOT command's protocol state, shared by blocking and event-driven I/O.
use super::*;
pub(super) trait Payload {
    fn length(&self)->usize;
    fn incoming(&self)->bool;
    fn present(&self)->bool;
    fn transfer(&mut self)->Data<'_>;
}
impl Payload for Data<'_> {
    fn length(&self)->usize{Data::length(self)}
    fn incoming(&self)->bool{Data::incoming(self)}
    fn present(&self)->bool{!matches!(self,Data::None)}
    fn transfer(&mut self)->Data<'_>{match self{Data::None=>Data::None,Data::In(b)=>Data::In(b),Data::Out(b)=>Data::Out(b)}}
}
enum Phase {Command,Data,Status{retried:bool},Done}
pub(super) enum Step {Next{clear:Option<u8>},Done(Completion)}
pub(super) struct Command<D> {pub data:D,interface:Interface,tag:u32,length:u32,actual:usize,cbw:[u8;31],csw:[u8;13],phase:Phase}
impl<D:Payload> Command<D> {
    pub fn new(interface:Interface,tag:u32,lun:u8,cdb:&[u8],data:D)->Result<Self>{
        let length=u32::try_from(data.length()).map_err(|_|Error::Bounds)?;
        let cbw=command_wrapper(tag,lun,cdb,length,data.incoming())?;
        Ok(Self{data,interface,tag,length,actual:0,cbw,csw:[0;13],phase:Phase::Command})
    }
    pub fn transfer(&mut self)->Result<(u8,Data<'_>)>{
        Ok(match self.phase {
            Phase::Command=>(self.interface.output.address,Data::Out(&self.cbw)),
            Phase::Data=>(if self.data.incoming(){self.interface.input.address}else{self.interface.output.address},self.data.transfer()),
            Phase::Status{..}=>(self.interface.input.address,Data::In(&mut self.csw)),
            Phase::Done=>return Err(Error::Bounds),
        })
    }
    pub fn accept(&mut self,receipt:TransferResult)->Result<Step>{
        let mut clear=None;
        match self.phase {
            Phase::Command=>{
                if receipt.stalled || receipt.bytes!=31{return Err(Error::Completion);}
                self.phase=if self.data.present(){Phase::Data}else{Phase::Status{retried:false}};
            },
            Phase::Data=>{
                if receipt.bytes>self.length as usize || (!self.data.incoming() && !receipt.stalled && receipt.bytes!=self.length as usize){return Err(Error::Completion);}
                self.actual=receipt.bytes;
                if receipt.stalled {clear=Some(if self.data.incoming(){self.interface.input.address}else{self.interface.output.address});}
                self.phase=Phase::Status{retried:false};
            },
            Phase::Status{retried}=>{
                if receipt.stalled && !retried {
                    clear=Some(self.interface.input.address);self.phase=Phase::Status{retried:true};
                }else{
                    if receipt.stalled || receipt.bytes!=13{return Err(Error::Completion);}
                    let completion=status_wrapper(&self.csw,self.tag,self.length,self.actual)?;
                    self.phase=Phase::Done;return Ok(Step::Done(completion));
                }
            },
            Phase::Done=>return Err(Error::Bounds),
        }
        Ok(Step::Next{clear})
    }
}
