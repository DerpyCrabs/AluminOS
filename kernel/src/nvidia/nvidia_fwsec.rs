//! Native FWSEC v3 preparation. Format references are NVIDIA MIT
//! kernel_gsp_fwsec.c and kernel_gsp_frts_tu102.c at ca2d03e6.
#![forbid(unsafe_code)]
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Layout, Signature, Interface }
type Result<T> = core::result::Result<T,Error>;
fn bytes(b:&[u8],o:usize,n:usize)->Result<&[u8]> {b.get(o..o.checked_add(n).ok_or(Error::Bounds)?).ok_or(Error::Bounds)}
fn word(b:&[u8],o:usize)->Result<u32> {Ok(u32::from_le_bytes(bytes(b,o,4)?.try_into().unwrap()))}
fn put(b:&mut [u8],o:usize,v:u32) {b[o..o+4].copy_from_slice(&v.to_le_bytes());}
#[derive(Clone,Copy)]
pub enum Command { Frts(u64), RestoreBoot }
pub struct Program<'a> {
    image:&'a [u8],signatures:&'a [u8],versions:u16,interface:usize,
    pub code_bytes:usize,pub data_bytes:usize,pub code_pa:u32,pub code_va:u32,pub data_pa:u32,
    pub signature_offset:usize,pub engine:u32,pub ucode:u32,
}
impl<'a> Program<'a> {
    pub fn parse(descriptor:&'a [u8],image:&'a [u8])->Result<Self> {
        let h=word(descriptor,0)?;
        if h&0xffff!=0x301 || (h>>16) as usize!=descriptor.len() || word(descriptor,4)? as usize!=image.len() {return Err(Error::Layout);}
        let code_bytes=word(descriptor,20)? as usize;let data_bytes=word(descriptor,32)? as usize;
        let code_pa=word(descriptor,16)?;let code_va=word(descriptor,24)?;let data_pa=word(descriptor,28)?;
        let signature_offset=word(descriptor,8)? as usize;let interface=word(descriptor,12)? as usize;
        let ids=word(descriptor,36)?;let engine=ids&0xffff;let ucode=(ids>>16)&255;let count=(ids>>24) as usize;
        let versions=word(descriptor,40)? as u16;
        if code_bytes==0 || data_bytes==0 || code_bytes%256!=0 || data_bytes%256!=0
            || code_bytes+data_bytes>image.len() || code_bytes>65536 || data_bytes>65536
            || code_pa!=0 || data_pa!=0 || code_va&255!=0
            || signature_offset%4!=0 || signature_offset.checked_add(384).is_none_or(|v|v>data_bytes)
            || interface>=data_bytes || engine!=0x400 || !(1..=16).contains(&ucode)
            || count==0 || count!=versions.count_ones() as usize || descriptor.len()!=44+count*384 {return Err(Error::Layout);}
        Ok(Self {image,signatures:&descriptor[44..],versions,interface,code_bytes,data_bytes,code_pa,code_va,data_pa,signature_offset,engine,ucode})
    }
    pub fn size(&self)->usize {self.image.len()}
    /// Validates every offset before changing destination. FRTS command ABI is
    /// firmware-owned; it is not exposed as an OS API.
    pub fn prepare(&self,destination:&mut [u8],fuses:u32,frts:u64)->Result<()> {
        self.prepare_command(destination,fuses,Command::Frts(frts))
    }
    pub fn prepare_command(&self,destination:&mut [u8],fuses:u32,request:Command)->Result<()> {
        let (frts,command_bytes,command_id)=match request {Command::Frts(offset)=>(offset,48,0x15),Command::RestoreBoot=>(0x20000,24,0x19)};
        if destination.len()<self.image.len() || frts==0 || frts&0x1ffff!=0 || frts>>12>u32::MAX as u64 {return Err(Error::Bounds);}
        if fuses&!0xffff!=0 {return Err(Error::Signature);}
        let version=32-fuses.leading_zeros();let selected=1u32<<version;
        if selected&u32::from(self.versions)==0 {return Err(Error::Signature);}
        let index=(u32::from(self.versions)&(selected-1)).count_ones() as usize;
        let signature=bytes(self.signatures,index*384,384)?;
        let data=bytes(self.image,self.code_bytes,self.data_bytes)?;
        let h=bytes(data,self.interface,4)?;
        if h[0]!=1 || h[1]!=4 || h[2]!=8 || h[3]<2 {return Err(Error::Interface);}
        let entries=bytes(data,self.interface+4,usize::from(h[3])*8)?;
        let mut mapper=None;
        for entry in entries.chunks_exact(8) {
            if word(entry,0)?==4 {
                if mapper.is_some() {return Err(Error::Interface);}
                mapper=Some(word(entry,4)? as usize);
            }
        }
        let mapper=mapper.ok_or(Error::Interface)?;bytes(data,mapper,64)?;
        let command=word(data,mapper+8)? as usize;let capacity=word(data,mapper+12)? as usize;
        if capacity<command_bytes {return Err(Error::Interface);} bytes(data,command,capacity)?;
        // Neither patch may corrupt the signature or interface metadata.
        let overlaps=|a:usize,n:usize,b:usize,m:usize|a<b+m && b<a+n;
        if overlaps(command,command_bytes,mapper,64) || overlaps(command,command_bytes,self.signature_offset,384)
            || overlaps(mapper+44,4,self.signature_offset,384) {return Err(Error::Interface);}
        destination.fill(0);destination[..self.image.len()].copy_from_slice(self.image);
        let data=&mut destination[self.code_bytes..self.code_bytes+self.data_bytes];
        data[self.signature_offset..self.signature_offset+384].copy_from_slice(signature);
        put(data,mapper+44,command_id);
        let command=&mut data[command..command+command_bytes];command.fill(0);
        for (o,v) in [(0,1),(4,24),(20,2)] {put(command,o,v);}
        if let Command::Frts(_) = request {
            for (o,v) in [(24,1),(28,20),(32,(frts>>12) as u32),(36,256),(40,2)] {put(command,o,v);}
        }
        Ok(())
    }
}
/// GA106 has no GA100 MMU-lock carveout. Reserve FRTS below VGA workspace
/// inside the top 256 MiB prepared by VBIOS (570.144 ChipHal dispatch).
pub fn frts_offset(fb_mb:u32,vga:u32)->Result<u64> {
    if !(1024..=32768).contains(&fb_mb) {return Err(Error::Layout);}
    let fb=u64::from(fb_mb)<<20;
    let vga=if vga&8!=0 {u64::from(vga>>8)<<16} else {fb-0x100000};
    if vga>fb || vga<fb-0x100000 {return Err(Error::Layout);}
    (vga&!0x1ffff).checked_sub(0x100000).filter(|v|*v>=fb-0x10000000).ok_or(Error::Bounds)
}
