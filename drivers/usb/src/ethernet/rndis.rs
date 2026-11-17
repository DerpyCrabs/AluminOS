//! Bounded Remote NDIS messages. All offsets are relative to byte eight;
//! identities and embedded lengths are checked before borrowing payload bytes.
use alloc::vec::Vec;
use crate::{Error,Result};
use aluminos_net::{FrameRef,MAX_FRAME_LEN};
pub const CURRENT_ADDRESS:u32=0x01010102;
pub const CURRENT_PACKET_FILTER:u32=0x0001010e;
pub const MEDIA_CONNECT_STATUS:u32=0x00010114;
pub const MAX_TRANSFER:usize=44+MAX_FRAME_LEN;
fn word(b:&[u8],at:usize)->Result<u32>{Ok(u32::from_le_bytes(b.get(at..at+4).ok_or(Error::Completion)?.try_into().unwrap()))}
fn set(b:&mut[u8],at:usize,value:u32){b[at..at+4].copy_from_slice(&value.to_le_bytes());}
fn message(kind:u32,id:u32,length:usize)->Result<Vec<u8>>{
    if id==0{return Err(Error::Bounds);}let mut b=alloc::vec![0;length];set(&mut b,0,kind);set(&mut b,4,length as u32);set(&mut b,8,id);Ok(b)
}
pub fn initialize(id:u32)->Result<Vec<u8>>{let mut b=message(2,id,24)?;set(&mut b,12,1);set(&mut b,20,MAX_TRANSFER as u32);Ok(b)}
pub fn query(id:u32,oid:u32)->Result<Vec<u8>>{let mut b=message(4,id,28)?;set(&mut b,12,oid);Ok(b)}
pub fn filter(id:u32,value:u32)->Result<Vec<u8>>{
    if value&!0x2f!=0{return Err(Error::Bounds);}
    let mut b=message(5,id,32)?;set(&mut b,12,CURRENT_PACKET_FILTER);set(&mut b,16,4);set(&mut b,20,20);set(&mut b,28,value);Ok(b)
}
pub fn keepalive(id:u32)->Result<Vec<u8>>{message(8,id,12)}
pub fn halt(id:u32)->Result<Vec<u8>>{message(3,id,12)}
fn completion(b:&[u8],kind:u32,id:u32,minimum:usize)->Result<()> {
    if id==0 || b.len()<minimum || word(b,0)?!=(kind|0x80000000) || word(b,4)? as usize!=b.len() || word(b,8)?!=id || word(b,12)?!=0{return Err(Error::Completion);}Ok(())
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Initialized {pub max_packets:u32,pub max_transfer:u32}
pub fn initialized(b:&[u8],id:u32)->Result<Initialized>{
    completion(b,2,id,52)?;
    if b.len()!=52 || word(b,16)?!=1 || word(b,20)?!=0 || word(b,24)?!=1 || word(b,28)?!=0 || word(b,32)?==0 || word(b,36)?<(MAX_TRANSFER as u32) || word(b,40)?!=0 || word(b,44)?!=0 || word(b,48)?!=0{return Err(Error::Unsupported);}
    Ok(Initialized{max_packets:word(b,32)?,max_transfer:word(b,36)?})
}
pub fn queried(b:&[u8],id:u32)->Result<&[u8]>{
    completion(b,4,id,24)?;
    let length=word(b,16)? as usize;let offset=word(b,20)? as usize;
    if length==0 {if offset!=0 && (offset<16 || offset.checked_add(8).is_none_or(|start|start>b.len())){return Err(Error::Completion);}return Ok(&b[24..24]);}
    let start=offset.checked_add(8).ok_or(Error::Bounds)?;let end=start.checked_add(length).ok_or(Error::Bounds)?;
    if start<24{return Err(Error::Completion);}b.get(start..end).ok_or(Error::Completion)
}
pub fn filtered(b:&[u8],id:u32)->Result<()>{completion(b,5,id,16)?;if b.len()!=16{return Err(Error::Completion);}Ok(())}
pub fn alive(b:&[u8],id:u32)->Result<()>{completion(b,8,id,16)?;if b.len()!=16{return Err(Error::Completion);}Ok(())}
pub fn response_available(b:&[u8])->Result<()>{if b!=[1,0,0,0,0,0,0,0]{return Err(Error::Completion);}Ok(())}
pub fn encode(frame:FrameRef<'_>)->Vec<u8>{
    let mut b=alloc::vec![0;44+frame.bytes().len()];let length=b.len() as u32;
    set(&mut b,0,1);set(&mut b,4,length);set(&mut b,8,36);set(&mut b,12,frame.bytes().len() as u32);b[44..].copy_from_slice(frame.bytes());b
}
/// Returns the first Ethernet frame and consumed message length, permitting
/// the owner to iterate a USB transfer containing more than one message.
pub fn decode(b:&[u8])->Result<(FrameRef<'_>,usize)>{
    if b.len()<44 || word(b,0)?!=1{return Err(Error::Completion);}
    let size=word(b,4)? as usize;let offset=word(b,8)? as usize;let length=word(b,12)? as usize;
    if !(44..=4096).contains(&size) || size>b.len() || offset<36{return Err(Error::Completion);}
    if (16..44).step_by(4).any(|at|word(b,at)!=Ok(0)){return Err(Error::Unsupported);}
    let start=offset.checked_add(8).ok_or(Error::Bounds)?;let end=start.checked_add(length).ok_or(Error::Bounds)?;
    let payload=b[..size].get(start..end).ok_or(Error::Completion)?;
    Ok((FrameRef::new(payload).map_err(|_|Error::Bounds)?,size))
}

/// Asynchronous media indications have no request ID or status payload.
pub fn indication(b:&[u8])->Result<bool>{
    if b.len()!=20 || word(b,0)?!=7 || word(b,4)?!=20 || word(b,12)?!=0 || word(b,16)?!=0{return Err(Error::Completion);}
    match word(b,8)?{0x4001000b=>Ok(true),0x4001000c=>Ok(false),_=>Err(Error::Unsupported)}
}
