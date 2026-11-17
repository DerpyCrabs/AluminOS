//! USB Attached SCSI information units and endpoint topology.
//! This module owns no DMA; transport scheduling and stream fences are separate.
mod asynchronous;
mod scsi;
pub use scsi::Commands;
pub use asynchronous::{Device,Ticket,Reply,Transport};
use crate::{Error,Result,configuration::{Configuration,Endpoint,Transfer}};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Mode {HighSpeed,SuperSpeed{streams:u16}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Interface {
    pub number:u8,pub alternate:u8,pub command:Endpoint,pub status:Endpoint,
    pub input:Endpoint,pub output:Endpoint,pub mode:Mode,
}
impl Interface {
    pub fn parse(config:&Configuration<'_>,number:u8,alternate:u8)->Result<Self>{
        let i=config.interface(number,alternate).ok_or(Error::Unsupported)?;
        if (i.class,i.subclass,i.protocol)!=(8,6,0x62) || i.endpoints.len()!=4{return Err(Error::Unsupported);}
        let mut pipes=[None;4];
        // A pipe usage descriptor belongs to the endpoint immediately before
        // it, not to an assumed endpoint number or configuration order.
        for &(address,d) in &i.endpoint_extra {
            if d[1]!=0x24{continue;}
            if d.len()!=4 || !(1..=4).contains(&d[2]) || d[3]!=0{return Err(Error::Descriptor);}
            let index=usize::from(d[2]-1);
            if pipes[index].is_some(){return Err(Error::Descriptor);}
            let endpoint=*i.endpoints.iter().find(|e|e.address==address).ok_or(Error::Descriptor)?;
            if pipes.iter().flatten().any(|e:&Endpoint|e.address==address){return Err(Error::Descriptor);}
            pipes[index]=Some(endpoint);
        }
        if i.extra.iter().filter(|d|d[1]==0x24).count()!=4{return Err(Error::Descriptor);}
        let [Some(command),Some(status),Some(input),Some(output)]=pipes else{return Err(Error::Descriptor);};
        if command.incoming() || !status.incoming() || !input.incoming() || output.incoming(){return Err(Error::Descriptor);}
        let endpoints=[command,status,input,output];
        if endpoints.iter().any(|e|e.transfer!=Transfer::Bulk || e.attributes!=2 || e.transactions!=1){return Err(Error::Unsupported);}
        let mode=if endpoints.iter().all(|e|e.packet==512 && e.companion.is_none()){Mode::HighSpeed}else{
            if endpoints.iter().any(|e|e.packet!=1024 || e.companion.is_none()) {return Err(Error::Unsupported);}
            if command.companion.unwrap().attributes!=0{return Err(Error::Descriptor);}
            let mut streams=u16::MAX;
            for e in [status,input,output] {
                let c=e.companion.unwrap();
                if c.attributes==0 || c.attributes>16 || c.bytes_per_interval!=0{return Err(Error::Descriptor);}
                streams=streams.min((1u32<<c.attributes).min(u32::from(u16::MAX)) as u16);
            }
            Mode::SuperSpeed{streams}
        };
        Ok(Self{number,alternate,command,status,input,output,mode})
    }
}

/// QEMU and the shared disk layer use standard CDBs up to 16 bytes and
/// peripheral-device-addressed LUNs. Extended CDBs require a separate contract.
pub fn command(tag:u16,lun:u8,cdb:&[u8])->Result<[u8;32]>{
    if tag==0 || cdb.is_empty() || cdb.len()>16{return Err(Error::Bounds);}
    let mut bytes=[0;32];bytes[0]=1;bytes[2..4].copy_from_slice(&tag.to_be_bytes());
    bytes[9]=lun;bytes[16..16+cdb.len()].copy_from_slice(cdb);Ok(bytes)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Task {Abort{tag:u16},LogicalUnitReset}
pub fn task(tag:u16,lun:u8,operation:Task)->Result<[u8;16]>{
    if tag==0{return Err(Error::Bounds);}
    let mut bytes=[0;16];bytes[0]=5;bytes[2..4].copy_from_slice(&tag.to_be_bytes());bytes[9]=lun;
    match operation {
        Task::Abort{tag:target}=>{
            if target==0 || target==tag{return Err(Error::Bounds);}
            bytes[4]=1;bytes[6..8].copy_from_slice(&target.to_be_bytes());
        },
        Task::LogicalUnitReset=>bytes[4]=8,
    }Ok(bytes)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Status<'a> {
    ReadReady,WriteReady,
    Sense{qualifier:u16,status:u8,sense:&'a[u8]},
    Response{additional:[u8;3],code:u8},
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Receipt<'a>{pub tag:u16,pub status:Status<'a>}
impl<'a> Receipt<'a>{
    pub fn parse(bytes:&'a[u8])->Result<Self>{
        if bytes.len()<4 || bytes[1]!=0{return Err(Error::Completion);}
        let tag=u16::from_be_bytes([bytes[2],bytes[3]]);if tag==0{return Err(Error::Completion);}
        let status=match bytes[0]{
            6|7 if bytes.len()==4=>if bytes[0]==6{Status::ReadReady}else{Status::WriteReady},
            3 if bytes.len()>=16=>{
                let n=usize::from(u16::from_be_bytes([bytes[14],bytes[15]]));
                if bytes.len()!=16+n || bytes[7..14].iter().any(|b|*b!=0){return Err(Error::Completion);}
                Status::Sense{qualifier:u16::from_be_bytes([bytes[4],bytes[5]]),status:bytes[6],sense:&bytes[16..]}
            },
            4 if bytes.len()==8=>Status::Response{additional:bytes[4..7].try_into().unwrap(),code:bytes[7]},
            _=>return Err(Error::Completion),
        };Ok(Self{tag,status})
    }
    pub fn for_tag(bytes:&'a[u8],expected:u16)->Result<Self>{
        let receipt=Self::parse(bytes)?;
        if receipt.tag!=expected{return Err(Error::Completion);}Ok(receipt)
    }
}
