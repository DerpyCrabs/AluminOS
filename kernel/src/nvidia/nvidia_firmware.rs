//! Bounds-checked NVIDIA 615 GA10x booter container. Original parser.
//! Format: NVIDIA MIT nouveau/extract-firmware-nouveau.py and kernel_gsp_booter.c
//! at tag 535.113.01. Firmware bytes retain NVIDIA's separate firmware license.
#![forbid(unsafe_code)]
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Header, Bounds, Layout, Signature }
pub struct Booter<'a> {
    pub image:&'a [u8], signatures:&'a [u8],
    pub code_offset:usize,pub code_bytes:usize,pub data_offset:usize,pub data_bytes:usize,
    pub signature_offset:usize,pub engine_mask:u32,pub ucode_id:u32,
}
fn word(bytes:&[u8],offset:usize)->Result<u32,Error> {
    let data=bytes.get(offset..offset.checked_add(4).ok_or(Error::Bounds)?).ok_or(Error::Bounds)?;
    Ok(u32::from_le_bytes(data.try_into().map_err(|_|Error::Bounds)?))
}
fn span(bytes:&[u8],start:usize,len:usize)->Result<&[u8],Error> {
    bytes.get(start..start.checked_add(len).ok_or(Error::Bounds)?).ok_or(Error::Bounds)
}
impl<'a> Booter<'a> {
    pub fn parse(bytes:&'a [u8])->Result<Self,Error> {
        if word(bytes,0)?!=0x10de || word(bytes,4)?!=1 || word(bytes,12)?!=24
            || word(bytes,8)? as usize!=bytes.len().checked_add(255).ok_or(Error::Bounds)? & !255 {
            return Err(Error::Header);
        }
        let payload=word(bytes,16)? as usize;let size=word(bytes,20)? as usize;
        if payload.checked_add(size)!=Some(bytes.len()) || size==0 || size%256!=0 {return Err(Error::Layout);}
        let sig_start=word(bytes,24)? as usize;let sig_bytes=word(bytes,28)? as usize;
        if sig_start!=60 || sig_bytes==0 || sig_bytes%384!=0 {return Err(Error::Signature);}
        let end=sig_start.checked_add(sig_bytes).ok_or(Error::Bounds)?;
        if word(bytes,32)? as usize!=end || word(bytes,36)? as usize!=end+4
            || word(bytes,40)? as usize!=end+8 || word(bytes,44)?!=12
            || word(bytes,48)? as usize!=end+20 || word(bytes,52)? as usize!=end+24
            || word(bytes,56)?!=36 || payload!=end+60 {return Err(Error::Layout);}
        let signatures=span(bytes,sig_start,sig_bytes)?;
        let signature_offset=word(bytes,end)? as usize;
        let engine_mask=word(bytes,end+12)?;let ucode_id=word(bytes,end+16)?;
        if word(bytes,end+4)?!=0 || word(bytes,end+20)? as usize!=sig_bytes/384
            || engine_mask!=1 || !(1..=16).contains(&ucode_id) {return Err(Error::Signature);}
        let header=end+24;
        let code_offset=word(bytes,header+20)? as usize;let code_bytes=word(bytes,header+24)? as usize;
        let data_offset=word(bytes,header+8)? as usize;let data_bytes=word(bytes,header+12)? as usize;
        if word(bytes,header)?!=0 || word(bytes,header+4)?!=256 || word(bytes,header+16)?!=1
            || word(bytes,header+28)?!=256 || word(bytes,header+32)?!=0
            || code_offset!=256 || code_bytes==0 || data_bytes==0
            || code_bytes%256!=0 || data_bytes%256!=0
            || code_offset.checked_add(code_bytes)!=Some(data_offset)
            || data_offset.checked_add(data_bytes)!=Some(size)
            || code_bytes>65536 || data_bytes>65536
            || signature_offset%4!=0 || signature_offset<data_offset || signature_offset.checked_add(384).is_none_or(|e|e>size) {
            return Err(Error::Layout);
        }
        Ok(Self {image:span(bytes,payload,size)?,signatures,code_offset,code_bytes,data_offset,data_bytes,
            signature_offset,engine_mask,ucode_id})
    }
    pub fn signature(&self,fuse_bits:u32)->Result<&'a [u8],Error> {
        if fuse_bits&!0xffff!=0 {return Err(Error::Signature);}
        let version=(32-fuse_bits.leading_zeros()) as usize;
        let count=self.signatures.len()/384;
        let index=if count==1 {0} else {count.checked_sub(version+1).ok_or(Error::Signature)?};
        span(self.signatures,index*384,384)
    }
    pub fn prepare(&self,destination:&mut [u8],fuse_bits:u32)->Result<(),Error> {
        let signature=self.signature(fuse_bits)?;
        if destination.len()<self.image.len() {return Err(Error::Bounds);}
        destination.fill(0);
        destination[..self.image.len()].copy_from_slice(self.image);
        destination[self.signature_offset..self.signature_offset+384].copy_from_slice(signature);
        Ok(())
    }
}
#[cfg(not(test))]
pub fn embedded()->Result<Booter<'static>,Error> {
    Booter::parse(include_bytes!(concat!(env!("OUT_DIR"),"/nvidia-booter-load.bin")))
}

#[cfg(not(test))]
pub fn embedded_unload()->Result<Booter<'static>,Error> {
    Booter::parse(include_bytes!(concat!(env!("OUT_DIR"),"/nvidia-booter-unload.bin")))
}
