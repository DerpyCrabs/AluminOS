//! Read-only GPT admission for writable partition owners (UEFI 2.10 chapter 5).
//! Both copies must agree before writable use; this code never repairs a disk.
use alloc::vec::Vec;
use crate::{BlockDevice,Completion,Error,SECTOR_BYTES};
pub type Guid=[u8;16]; // GPT wire order, not UUID display order.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Entry {pub kind:Guid,pub id:Guid,pub start:u64,pub sectors:u64,pub attributes:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Table {pub id:Guid,pub entries:Vec<Entry>}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Header {id:Guid,first:u64,last:u64,array:u64,count:usize,crc:u32}
fn u32_at(b:&[u8],i:usize)->u32{u32::from_le_bytes(b[i..i+4].try_into().unwrap())}
fn u64_at(b:&[u8],i:usize)->u64{u64::from_le_bytes(b[i..i+8].try_into().unwrap())}
pub fn crc32(bytes:&[u8])->u32 {
    let mut crc=!0u32;
    for &byte in bytes {crc^=u32::from(byte);for _ in 0..8 {crc=(crc>>1)^(0xedb88320u32.wrapping_mul(crc&1));}}
    !crc
}
fn header(bytes:&[u8],total:u64,backup:bool)->Result<Header,Error>{
    if total<68 || bytes.len()!=512 || &bytes[..8]!=b"EFI PART" {return Err(Error::Device)}
    if u32_at(bytes,8)!=0x10000 || u32_at(bytes,12)!=92 {return Err(Error::Unsupported)}
    let mut checked=[0;92];checked.copy_from_slice(&bytes[..92]);checked[16..20].fill(0);
    if crc32(&checked)!=u32_at(bytes,16)||bytes[20..24].iter().any(|&b|b!=0)||bytes[92..].iter().any(|&b|b!=0){return Err(Error::Device)}
    let (current,alternate)=if backup{(total-1,1)}else{(1,total-1)};
    if u64_at(bytes,24)!=current || u64_at(bytes,32)!=alternate{return Err(Error::Device)}
    let count=u32_at(bytes,80) as usize;
    if !(128..=1024).contains(&count)||u32_at(bytes,84)!=128{return Err(Error::Unsupported)}
    let h=Header{id:bytes[56..72].try_into().unwrap(),first:u64_at(bytes,40),last:u64_at(bytes,48),array:u64_at(bytes,72),count,crc:u32_at(bytes,88)};
    let blocks=(count*128).div_ceil(SECTOR_BYTES) as u64;
    let end=h.array.checked_add(blocks).ok_or(Error::Bounds)?;
    let backup_array=total.checked_sub(1+blocks).ok_or(Error::Bounds)?;
    if h.id==[0;16]||h.first>h.last||h.first<2+blocks||h.last>=backup_array{return Err(Error::Device)}
    if (!backup&&(h.array<2||end>h.first)) || (backup&&(h.array<=h.last||end>total-1)){return Err(Error::Device)}
    Ok(h)
}
fn protective_mbr(bytes:&[u8],total:u64)->Result<(),Error>{
    if total<68||bytes.len()!=512||bytes[510..]!=[0x55,0xaa]{return Err(Error::Device)}
    let first=&bytes[446..462];
    if first[0]!=0||first[4]!=0xee||u32_at(first,8)!=1||u64::from(u32_at(first,12))!=(total-1).min(u64::from(u32::MAX))||bytes[462..510].iter().any(|&b|b!=0){return Err(Error::Unsupported)}
    Ok(())
}
impl Table {
    pub fn parse(total:u64,mbr:&[u8],primary:&[u8],entries:&[u8],backup:&[u8],backup_entries:&[u8])->Result<Self,Error>{
        protective_mbr(mbr,total)?;
        let a=header(primary,total,false)?;let b=header(backup,total,true)?;
        if a.id!=b.id||a.first!=b.first||a.last!=b.last||a.count!=b.count||a.crc!=b.crc||entries.len()!=a.count*128||entries!=backup_entries||crc32(entries)!=a.crc{return Err(Error::Device)}
        let mut result=Vec::new();result.try_reserve_exact(a.count).map_err(|_|Error::Resources)?;
        for bytes in entries.chunks_exact(128) {
            let kind:Guid=bytes[..16].try_into().unwrap();
            if kind==[0;16]{continue}
            let id:Guid=bytes[16..32].try_into().unwrap();let start=u64_at(bytes,32);let last=u64_at(bytes,40);
            if id==[0;16]||start<a.first||last>a.last||start>last{return Err(Error::Device)}
            let entry=Entry{kind,id,start,sectors:last-start+1,attributes:u64_at(bytes,48)};
            if result.iter().any(|old:&Entry|old.id==id || (old.start<=last && start<old.start+old.sectors)){return Err(Error::Device)}
            result.push(entry);
        }
        Ok(Self{id:a.id,entries:result})
    }
    pub fn find(&self,id:Guid)->Option<&Entry>{self.entries.iter().find(|entry|entry.id==id)}
}

/// Reads through the normal asynchronous transport; at most one read in flight.
/// No on-disk sizes become allocation sizes until the bounded header is checked.
pub struct Discover<D:BlockDevice>{device:Option<D>,total:u64,phase:usize,buffers:[Vec<u8>;5],base:u64,bytes:usize,pending:Option<(u64,u32)>}
impl<D:BlockDevice> Discover<D>{
    pub fn new(device:D)->Result<Self,Error>{
        let total=device.geometry().sectors;
        if total<68||device.queue_depth()==0||device.max_transfer_sectors()==0{return Err(Error::Unsupported)}
        Ok(Self{device:Some(device),total,phase:0,buffers:core::array::from_fn(|_|Vec::new()),base:0,bytes:512,pending:None})
    }
    pub fn poll(&mut self)->Result<Option<(D,Table)>,Error>{
        let result=self.step();
        if result.is_err(){self.phase=usize::MAX;}
        result
    }
    fn step(&mut self)->Result<Option<(D,Table)>,Error>{
        if self.phase>=5{return Err(Error::Device)}
        let device=self.device.as_mut().ok_or(Error::Device)?;
        if let Some((sector,sectors))=self.pending {
            let Some(done)=device.poll()? else{return Ok(None)};
            let Completion::Read{sector:actual,data}=done else{return Err(Error::Device)};
            if actual!=sector||data.len()!=sectors as usize*SECTOR_BYTES{return Err(Error::Device)}
            self.buffers[self.phase].extend_from_slice(&data);self.pending=None;
        }
        if self.buffers[self.phase].len()>=self.bytes {
            match self.phase {
                0=>{protective_mbr(&self.buffers[0],self.total)?;self.phase=1;self.base=1;self.bytes=512;},
                1=>{header(&self.buffers[1],self.total,false)?;self.phase=2;self.base=self.total-1;self.bytes=512;},
                2=>{header(&self.buffers[2],self.total,true)?;let h=header(&self.buffers[1],self.total,false)?;self.phase=3;self.base=h.array;self.bytes=h.count*128;},
                3=>{let h=header(&self.buffers[2],self.total,true)?;self.phase=4;self.base=h.array;self.bytes=h.count*128;},
                4=>{
                    let table=Table::parse(self.total,&self.buffers[0],&self.buffers[1],&self.buffers[3][..self.bytes_of_primary()?],&self.buffers[2],&self.buffers[4][..self.bytes])?;
                    self.phase=5;return Ok(Some((self.device.take().ok_or(Error::Device)?,table)))
                },_=>unreachable!(),
            }
        }
        let buffer=&mut self.buffers[self.phase];let rounded=self.bytes.div_ceil(SECTOR_BYTES)*SECTOR_BYTES;
        if buffer.capacity()<rounded {buffer.try_reserve_exact(rounded-buffer.len()).map_err(|_|Error::Resources)?;}
        let sectors=((rounded-buffer.len())/SECTOR_BYTES).min(self.device.as_ref().unwrap().max_transfer_sectors() as usize) as u32;
        let sector=self.base+(buffer.len()/SECTOR_BYTES) as u64;
        self.device.as_mut().unwrap().try_read(sector,sectors)?;self.pending=Some((sector,sectors));Ok(None)
    }
    fn bytes_of_primary(&self)->Result<usize,Error>{Ok(header(&self.buffers[1],self.total,false)?.count*128)}
}
