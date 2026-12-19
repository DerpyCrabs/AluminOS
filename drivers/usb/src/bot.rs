//! USB Mass Storage Bulk-Only Transport (USB-IF revision 1.0).
//! Wire protocol and recovery ordering; native bulk DMA integration is separate.
use crate::{Error,Result,configuration::{Configuration,Endpoint,Transfer}};
mod command;
mod asynchronous;
pub use asynchronous::{AsyncDevice,AsyncTransport,OwnedData,Reply};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Interface {pub number:u8,pub input:Endpoint,pub output:Endpoint}
impl Interface {
    pub fn parse(config:&Configuration<'_>,number:u8)->Result<Self> {
        let i=config.interface(number,0).ok_or(Error::Unsupported)?;
        if (i.class,i.subclass,i.protocol)!=(8,6,0x50) || i.endpoints.len()!=2 {return Err(Error::Unsupported);}
        let input=i.endpoints.iter().find(|e|e.incoming()).copied().ok_or(Error::Descriptor)?;
        let output=i.endpoints.iter().find(|e|!e.incoming()).copied().ok_or(Error::Descriptor)?;
        if [input,output].iter().any(|e|e.transfer!=Transfer::Bulk || e.attributes!=2 || e.transactions!=1
            || e.companion.is_some_and(|c|c.attributes!=0)) {return Err(Error::Unsupported);}
        Ok(Self{number,input,output})
    }
}

/// A completed bulk operation returns its actual byte count. A stalled operation
/// must also return the bytes transferred before the stall (especially for IN).
/// Buffers remain owned by the adapter until DMA is quiescent, even on error.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct TransferResult {pub bytes:usize,pub stalled:bool}
pub trait Transport {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize>;
    fn bulk_in(&mut self,endpoint:u8,data:&mut[u8])->Result<TransferResult>;
    fn bulk_out(&mut self,endpoint:u8,data:&[u8])->Result<TransferResult>;
    /// Clear device HALT and restore the host endpoint's transfer state. Must
    /// quiesce previous DMA before allowing reuse; merely clearing USB HALT is insufficient.
    fn clear_halt(&mut self,endpoint:u8)->Result<()>;
}
pub enum Data<'a> {None,In(&'a mut[u8]),Out(&'a[u8])}
impl Data<'_> {
    fn length(&self)->usize {match self{Self::None=>0,Self::In(d)=>d.len(),Self::Out(d)=>d.len()}}
    fn incoming(&self)->bool {matches!(self,Self::In(_))}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Status {Passed,Failed}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Completion {pub status:Status,pub processed:u32}

pub fn command_wrapper(tag:u32,lun:u8,cdb:&[u8],length:u32,incoming:bool)->Result<[u8;31]> {
    let mut bytes = [0; 31];
    let count = crate::usbp_ffi::usbp_command(false, tag, lun, cdb, length, incoming, &mut bytes);
    (count == bytes.len()).then_some(bytes).ok_or(Error::Bounds)
}
pub fn status_wrapper(bytes:&[u8],tag:u32,length:u32,transferred:usize)->Result<Completion> {
    let receipt = crate::usbp_ffi::usbp_csw(bytes, tag, length, transferred as u64);
    crate::usbp_ffi::check(receipt.error)?;
    let status = if receipt.status == 0 { Status::Passed } else { Status::Failed };
    Ok(Completion { status, processed: receipt.processed })
}

pub struct Device {interface:Interface,max_lun:u8,next_tag:u32,recovery:bool}
impl Device {
    pub fn discover<T:Transport>(transport:&mut T,interface:Interface)->Result<Self> {
        let mut lun=[0];
        match transport.control([0xa1,0xfe,0,0,interface.number,0,1,0],&mut lun) {
            Ok(1) if lun[0]<=15=>{},
            // BOT permits GET_MAX_LUN to stall for a single-LUN device.
            Err(Error::Stall)=>lun[0]=0,
            Ok(_)=>return Err(Error::Descriptor),Err(e)=>return Err(e),
        }
        Ok(Self{interface,max_lun:lun[0],next_tag:1,recovery:false})
    }
    pub fn max_lun(&self)->u8 {self.max_lun}
    pub fn needs_recovery(&self)->bool {self.recovery}
    /// Never replay a failed write automatically: its completion may be unknown.
    pub fn execute<T:Transport>(&mut self,t:&mut T,lun:u8,cdb:&[u8],data:Data<'_>)->Result<Completion> {
        let mut command=self.begin(lun,cdb,data)?;
        loop {
            let (endpoint,data)=command.transfer()?;
            let receipt=match data {
                Data::In(bytes)=>t.bulk_in(endpoint,bytes)?,
                Data::Out(bytes)=>t.bulk_out(endpoint,bytes)?,
                Data::None=>return Err(Error::Bounds),
            };
            match command.accept(receipt)? {
                command::Step::Next{clear}=>{if let Some(endpoint)=clear{t.clear_halt(endpoint)?;}},
                command::Step::Done(completion)=>{self.recovery=false;return Ok(completion);},
            }
        }
    }
    fn begin<D:command::Payload>(&mut self,lun:u8,cdb:&[u8],data:D)->Result<command::Command<D>> {
        if self.recovery{return Err(Error::Busy);}
        if lun>self.max_lun{return Err(Error::Bounds);}
        let command=command::Command::new(self.interface,self.next_tag,lun,cdb,data)?;
        self.next_tag=self.next_tag.wrapping_add(1);
        // Once submission can reach the device, only valid CSW or reset may
        // reopen admission. Neither execution path replays data commands.
        self.recovery=true;Ok(command)
    }
    pub fn recover<T:Transport>(&mut self,t:&mut T)->Result<()> {
        self.recovery=true;
        if t.control([0x21,0xff,0,0,self.interface.number,0,0,0],&mut[])?!=0 {return Err(Error::Completion);}
        t.clear_halt(self.interface.input.address)?;
        t.clear_halt(self.interface.output.address)?;
        self.recovery=false;Ok(())
    }
}
