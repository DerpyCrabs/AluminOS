//! Disk commands shared by BOT and UAS transports. Addresses and counts
//! are logical blocks; callers must not confuse them with 512-byte OS sectors.
use crate::bot::{self,Data,Completion,Status};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Sense {pub key:u8,pub asc:u8,pub ascq:u8}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error {Transport(crate::Error),Command(Sense),Malformed,Unsupported,Bounds}
pub type Result<T>=core::result::Result<T,Error>;
pub trait Commands {
    fn execute(&mut self,lun:u8,cdb:&[u8],data:Data<'_>)->crate::Result<Completion>;
    /// BOT fetches sense separately; UAS already carries it in the status IU.
    fn sense(&mut self,lun:u8)->Result<Sense> {
        let mut bytes=[0;252];
        let result=self.execute(lun,&[3,0,0,0,252,0],Data::In(&mut bytes)).map_err(Error::Transport)?;
        if result.status!=Status::Passed || result.processed>252{return Err(Error::Malformed);}
        Sense::parse(&bytes[..result.processed as usize])
    }
}
pub struct BotCommands<'a,T:bot::Transport> {pub device:&'a mut bot::Device,pub transport:&'a mut T}
impl<T:bot::Transport> Commands for BotCommands<'_,T> {
    fn execute(&mut self,lun:u8,cdb:&[u8],data:Data<'_>)->crate::Result<Completion>{self.device.execute(self.transport,lun,cdb,data)}
}
impl Sense {
    pub fn parse(bytes:&[u8])->Result<Self> {
        if bytes.len()<8 || usize::from(bytes[7])+8>bytes.len(){return Err(Error::Malformed);}
        match bytes[0]&0x7f {
            0x70|0x71 if bytes.len()>=14 && bytes[7]>=6=>Ok(Self{key:bytes[2]&15,asc:bytes[12],ascq:bytes[13]}),
            0x72|0x73=>Ok(Self{key:bytes[1]&15,asc:bytes[2],ascq:bytes[3]}),
            _=>Err(Error::Malformed),
        }
    }
}
fn execute<C:Commands>(c:&mut C,lun:u8,cdb:&[u8],data:Data<'_>)->Result<u32> {
    let result=c.execute(lun,cdb,data).map_err(Error::Transport)?;
    if result.status==Status::Passed {return Ok(result.processed);}
    Err(Error::Command(c.sense(lun)?))
}
/// Peripheral-device LUN addressing used by the QEMU UAS target. Reject an
/// incomplete/ambiguous list instead of publishing a silently truncated set.
pub fn parse_luns(bytes:&[u8])->Result<alloc::vec::Vec<u8>> {
    if bytes.len()<8 || bytes[4..8]!=[0;4]{return Err(Error::Malformed);}
    let length=u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    if length==0 || length%8!=0 || length>256*8 || length.checked_add(8)!=Some(bytes.len()){return Err(Error::Malformed);}
    let mut luns=alloc::vec::Vec::new();
    for entry in bytes[8..].chunks_exact(8) {
        if entry[0]!=0 || entry[2..]!=[0;6]{return Err(Error::Unsupported);}
        if luns.contains(&entry[1]){return Err(Error::Malformed);}luns.push(entry[1]);
    }
    Ok(luns)
}
pub fn report_luns<C:Commands>(c:&mut C)->Result<alloc::vec::Vec<u8>> {
    let mut bytes=[0;8+256*8];let mut cdb=[0;12];cdb[0]=0xa0;
    cdb[6..10].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    let n=execute(c,0,&cdb,Data::In(&mut bytes))? as usize;
    if n>bytes.len(){return Err(Error::Malformed);}parse_luns(&bytes[..n])
}
fn exact<C:Commands>(c:&mut C,lun:u8,cdb:&[u8],data:Data<'_>,expected:u32)->Result<()> {
    if execute(c,lun,cdb,data)?!=expected {return Err(Error::Malformed);}Ok(())
}
/// Idempotent readiness probes consume reset/startup UNIT ATTENTION without
/// replaying reads or writes. Preserve the final SCSI sense on failure.
pub fn test_unit_ready<C:Commands>(c:&mut C,lun:u8)->Result<()> {
        let mut ready=false;let mut last_sense=None;
        for _ in 0..3 {
            match exact(c,lun,&[0;6],Data::None,0) {
                Ok(())=>{ready=true;break;},Err(Error::Command(s))=>last_sense=Some(s),Err(e)=>return Err(e),
            }
        }
        if !ready {return Err(Error::Command(last_sense.ok_or(Error::Malformed)?));}
    Ok(())
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Capacity {pub blocks:u64,pub block_bytes:u32}
impl Capacity {
    pub fn read10(bytes:&[u8])->Result<Option<Self>> {
        if bytes.len()!=8 {return Err(Error::Malformed);}
        let last=u32::from_be_bytes(bytes[..4].try_into().unwrap());
        if last==u32::MAX {return Ok(None);}
        Self::new(u64::from(last),u32::from_be_bytes(bytes[4..].try_into().unwrap())).map(Some)
    }
    pub fn read16(bytes:&[u8])->Result<Self> {
        if bytes.len()!=32 {return Err(Error::Malformed);}
        Self::new(u64::from_be_bytes(bytes[..8].try_into().unwrap()),u32::from_be_bytes(bytes[8..12].try_into().unwrap()))
    }
    fn new(last:u64,block_bytes:u32)->Result<Self> {
        // The block service accepts integral 512-byte sectors. Do not silently
        // reinterpret unusual block sizes or admit an overflowing byte capacity.
        if !(512..=4096).contains(&block_bytes) || !block_bytes.is_power_of_two(){return Err(Error::Unsupported);}
        let blocks=last.checked_add(1).ok_or(Error::Bounds)?;
        blocks.checked_mul(u64::from(block_bytes)).ok_or(Error::Bounds)?;
        Ok(Self{blocks,block_bytes})
    }
    pub fn command(self,write:bool,lba:u64,bytes:usize)->Result<[u8;16]> {
        if !(512..=4096).contains(&self.block_bytes) || !self.block_bytes.is_power_of_two(){return Err(Error::Unsupported);}
        if bytes==0 || bytes%self.block_bytes as usize!=0 {return Err(Error::Bounds);}
        let blocks=u32::try_from(bytes/self.block_bytes as usize).map_err(|_|Error::Bounds)?;
        if lba.checked_add(u64::from(blocks)).is_none_or(|end|end>self.blocks) {return Err(Error::Bounds);}
        let mut cdb=[0;16];cdb[0]=if write{0x8a}else{0x88};
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());cdb[10..14].copy_from_slice(&blocks.to_be_bytes());Ok(cdb)
    }
}
pub struct Disk {pub lun:u8,pub capacity:Capacity,pub read_only:bool,pub supports_flush:bool}
impl Disk {
    pub fn discover<C:Commands>(c:&mut C,lun:u8)->Result<Self> {
        let mut inquiry=[0;36];
        exact(c,lun,&[0x12,0,0,0,36,0],Data::In(&mut inquiry),36)?;
        // Only a connected direct-access disk is in scope, never CD-ROM.
        if inquiry[0]!=0 || inquiry[3]&15<2 || inquiry[4]<31 {return Err(Error::Unsupported);}
        test_unit_ready(c,lun)?;
        let mut bytes=[0;8];exact(c,lun,&[0x25,0,0,0,0,0,0,0,0,0],Data::In(&mut bytes),8)?;
        let capacity=if let Some(capacity)=Capacity::read10(&bytes)? {capacity}else{
            let mut bytes=[0;32];let mut cdb=[0;16];cdb[0]=0x9e;cdb[1]=0x10;cdb[13]=32;
            exact(c,lun,&cdb,Data::In(&mut bytes),32)?;Capacity::read16(&bytes)?
        };
        let mut mode=[0;4];exact(c,lun,&[0x1a,8,0x3f,0,4,0],Data::In(&mut mode),4)?;
        if mode[0]<3 {return Err(Error::Malformed);}
        let read_only=mode[2]&0x80!=0;
        let supports_flush=match exact(c,lun,&[0x35,0,0,0,0,0,0,0,0,0],Data::None,0) {
            Ok(())=>true,Err(Error::Command(s)) if s.key==5 && s.asc==0x20=>false,Err(e)=>return Err(e),
        };
        Ok(Self{lun,capacity,read_only,supports_flush})
    }
    pub fn read<C:Commands>(&self,c:&mut C,lba:u64,bytes:&mut[u8])->Result<()> {
        let cdb=self.capacity.command(false,lba,bytes.len())?;
        let n=u32::try_from(bytes.len()).map_err(|_|Error::Bounds)?;
        exact(c,self.lun,&cdb,Data::In(bytes),n)
    }
    pub fn write<C:Commands>(&self,c:&mut C,lba:u64,bytes:&[u8])->Result<()> {
        if self.read_only {return Err(Error::Unsupported);}
        let cdb=self.capacity.command(true,lba,bytes.len())?;
        let n=u32::try_from(bytes.len()).map_err(|_|Error::Bounds)?;
        exact(c,self.lun,&cdb,Data::Out(bytes),n)
    }
    pub fn flush<C:Commands>(&self,c:&mut C)->Result<()> {
        if !self.supports_flush{return Err(Error::Unsupported);}
        exact(c,self.lun,&[0x35,0,0,0,0,0,0,0,0,0],Data::None,0)
    }
}
