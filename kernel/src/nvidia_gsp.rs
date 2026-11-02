//! Original checked 615.78.08 GA10x GSP container, radix and WPR encoding.
//! Protocol references: NVIDIA MIT kernel_gsp.c, kernel_gsp_tu102.c,
//! rmRiscvUcode.h and gsp_fw_wpr_meta.h at tag 615.78.08.
#![forbid(unsafe_code)]
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Header, Missing, Duplicate, Layout }
type Result<T> = core::result::Result<T,Error>;
fn span(b:&[u8],o:usize,n:usize)->Result<&[u8]> {b.get(o..o.checked_add(n).ok_or(Error::Bounds)?).ok_or(Error::Bounds)}
fn u16at(b:&[u8],o:usize)->Result<usize> {Ok(u16::from_le_bytes(span(b,o,2)?.try_into().unwrap()) as usize)}
fn u32at(b:&[u8],o:usize)->Result<u32> {Ok(u32::from_le_bytes(span(b,o,4)?.try_into().unwrap()))}
fn u64at(b:&[u8],o:usize)->Result<u64> {Ok(u64::from_le_bytes(span(b,o,8)?.try_into().unwrap()))}
fn extent(b:&[u8],o:u64,n:u64)->Result<&[u8]> {span(b,usize::try_from(o).map_err(|_|Error::Bounds)?,usize::try_from(n).map_err(|_|Error::Bounds)?)}
fn put(b:&mut [u8],o:usize,v:u64) {b[o..o+8].copy_from_slice(&v.to_le_bytes());}
pub struct Firmware<'a> {pub image:&'a [u8],pub signature:&'a [u8]}
impl<'a> Firmware<'a> {
    pub fn parse(b:&'a [u8])->Result<Self> {
        if span(b,0,7)?!=b"\x7fELF\x02\x01\x01" || u16at(b,18)?!=243 || u16at(b,52)?!=64 || u16at(b,58)?!=64 {return Err(Error::Header);}
        let count=u16at(b,60)?;let names=u16at(b,62)?;
        if count==0 || count>64 || names>=count {return Err(Error::Header);}
        let table=extent(b,u64at(b,40)?,(count*64) as u64)?;
        let h=&table[names*64..names*64+64];let strings=extent(b,u64at(h,24)?,u64at(h,32)?)?;
        let mut image=None;let mut signature=None;let mut version=None;
        for h in table.chunks_exact(64) {
            let off=u32at(h,0)? as usize;let rest=strings.get(off..).ok_or(Error::Bounds)?;
            let end=rest.iter().position(|v|*v==0).ok_or(Error::Header)?;
            let slot=match &rest[..end] {b".fwimage"=>&mut image,b".fwsignature_ga10x"=>&mut signature,b".fwversion"=>&mut version,_=>continue};
            if u32at(h,4)?!=1 {return Err(Error::Header);}
            let data=extent(b,u64at(h,24)?,u64at(h,32)?)?;
            if slot.replace(data).is_some() {return Err(Error::Duplicate);}
        }
        let image=image.ok_or(Error::Missing)?;let signature=signature.ok_or(Error::Missing)?;
        if version!=Some(&b"615.78.08\0"[..]) || image.is_empty() || image.len()>128*1024*1024 || image.len()%4096!=0 || signature.len()!=4096 {return Err(Error::Layout);}
        Ok(Self {image,signature})
    }
}
pub struct Bootloader<'a> {pub image:&'a [u8],pub code:u64,pub data:u64,pub manifest:u64,pub app_version:u32}
impl<'a> Bootloader<'a> {
    pub fn parse(b:&'a [u8])->Result<Self> {
        if u32at(b,0)?!=0x10de || u32at(b,4)?!=1 || u32at(b,8)? as usize!=(b.len().checked_add(255).ok_or(Error::Bounds)?&!255)
            || u32at(b,12)?!=24 || u32at(b,16)?!=108 || u32at(b,24)?!=5 {return Err(Error::Header);}
        let size=u32at(b,20)? as usize;if 108+size!=b.len() || size==0 || size%4096!=0 {return Err(Error::Layout);}
        let image=span(b,108,size)?;let d=span(b,24,84)?;
        for (offset,length) in [(4,8),(12,16),(32,36),(40,44),(48,52)] {span(image,u32at(d,offset)? as usize,u32at(d,length)? as usize)?;}
        if u32at(d,76)? as usize!=size || u32at(d,56)?!=1 {return Err(Error::Layout);}
        Ok(Self {image,code:u64::from(u32at(d,48)?),data:u64::from(u32at(d,40)?),manifest:u64::from(u32at(d,32)?),app_version:u32at(d,28)?})
    }
}
#[derive(Debug)]
pub struct Radix {pub total_bytes:usize,pub data_offset:usize,pages:usize,leaves:usize}
impl Radix {
    pub fn new(size:usize)->Result<Self> {
        if size==0 || size>128*1024*1024 {return Err(Error::Bounds);}
        let pages=size.div_ceil(4096);let leaves=pages.div_ceil(512);let data_offset=(2+leaves)*4096;
        Ok(Self {total_bytes:data_offset+pages*4096,data_offset,pages,leaves})
    }
    pub fn encode(&self,out:&mut [u8],address:u64,image:&[u8])->Result<()> {
        if image.len().div_ceil(4096)!=self.pages || image.is_empty() || out.len()!=self.total_bytes || address==0 || address&4095!=0
            || address.checked_add(self.total_bytes as u64).is_none_or(|e|e>1<<40) {return Err(Error::Bounds);}
        out.fill(0);put(out,0,address+4096);
        for i in 0..self.leaves {put(out,4096+i*8,address+(8192+i*4096) as u64);}
        for i in 0..self.pages {put(out,8192+i*8,address+(self.data_offset+i*4096) as u64);}
        out[self.data_offset..self.data_offset+image.len()].copy_from_slice(image);Ok(())
    }
}
#[derive(Debug)]
pub struct Layout {pub fb:u64,pub vga:u64,pub frts:u64,pub boot:u64,pub firmware:u64,pub heap:u64,pub heap_bytes:u64,pub wpr:u64,pub non_wpr:u64}
impl Layout {
    pub fn ga106(fb_mb:u32,frts:u64,boot_bytes:usize,image_bytes:usize)->Result<Self> {
        let fb=u64::from(fb_mb)<<20;
        if !(1024..=32768).contains(&fb_mb) || frts&0x1ffff!=0 || frts.checked_add(0x100000).is_none_or(|v|v>fb) || frts<fb-0x10000000 || boot_bytes==0 || image_bytes==0 {return Err(Error::Layout);}
        let boot=frts.checked_sub(boot_bytes as u64).ok_or(Error::Bounds)?&!4095;
        let firmware=boot.checked_sub(image_bytes as u64).ok_or(Error::Bounds)?&!65535;
        let gb=fb.div_ceil(1<<30);let wanted=(22+8+96)*0x100000+(gb*96*1024).div_ceil(0x100000)*0x100000;
        let available=0x10000000u64.checked_sub(0x200000+(fb-firmware).div_ceil(0x100000)*0x100000).ok_or(Error::Bounds)?;
        let heap_bytes=wanted.min(available);if heap_bytes<88*0x100000 {return Err(Error::Layout);}
        let heap=firmware.checked_sub(heap_bytes).ok_or(Error::Bounds)?&!0xfffff;
        let wpr=heap.checked_sub(0x100000).ok_or(Error::Bounds)?;let non_wpr=wpr.checked_sub(0x100000).ok_or(Error::Bounds)?;
        if non_wpr<fb-0x10000000 {return Err(Error::Layout);}
        Ok(Self {fb,vga:frts+0x100000,frts,boot,firmware,heap,heap_bytes:(firmware-heap)&!0xfffff,wpr,non_wpr})
    }
    pub fn metadata(&self,radix:u64,image_bytes:usize,boot:u64,loader:&Bootloader<'_>,signature:u64)->Result<[u8;256]> {
        for (address,size) in [(radix,4096),(boot,loader.image.len()),(signature,4096)] {
            if address==0 || address&4095!=0 || address.checked_add(size as u64).is_none_or(|e|e>1<<40) {return Err(Error::Bounds);}
        }
        let values=[0xdc3aae21371a60b3,1,radix,image_bytes as u64,boot,loader.image.len() as u64,loader.code,loader.data,loader.manifest,
            signature,4096,self.non_wpr,self.non_wpr,0x100000,self.wpr,self.heap,self.heap_bytes,self.firmware,self.boot,self.frts,0x100000,self.frts+0x100000,self.fb,self.vga,self.fb-self.vga];
        let mut bytes=[0;256];for (i,v) in values.into_iter().enumerate() {put(&mut bytes,i*8,v);}bytes[241]=1;Ok(bytes)
    }
}
#[cfg(not(test))]
pub fn embedded_ucodes()->&'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"),"/nvidia-ucodes.bin"))
}
#[cfg(not(test))]
pub fn embedded()->Result<(Firmware<'static>,Bootloader<'static>)> {
    Ok((Firmware::parse(include_bytes!(concat!(env!("OUT_DIR"),"/nvidia-gsp.bin")))?,Bootloader::parse(include_bytes!(concat!(env!("OUT_DIR"),"/nvidia-bootloader.bin")))?))
}
