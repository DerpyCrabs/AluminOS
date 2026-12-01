//! Original bounded reader for NVIDIA ROM/IFR, PCI/NPDE and BIT containers.
//! Format references: NVIDIA MIT kernel_gsp_vbios_tu102.c, kernel_gsp_fwsec.c
//! and platform/pci_exp_table.h (open-gpu-kernel-modules ca2d03e6).
#![forbid(unsafe_code)]
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Header {offset:usize,value:usize}, Layout, Missing, Ambiguous }
type Result<T> = core::result::Result<T,Error>;
fn span(b:&[u8],o:usize,n:usize)->Result<&[u8]> {b.get(o..o.checked_add(n).ok_or(Error::Bounds)?).ok_or(Error::Bounds)}
fn byte(b:&[u8],o:usize)->Result<u8> {Ok(span(b,o,1)?[0])}
fn short(b:&[u8],o:usize)->Result<usize> {Ok(u16::from_le_bytes(span(b,o,2)?.try_into().unwrap()) as usize)}
fn word(b:&[u8],o:usize)->Result<usize> {Ok(u32::from_le_bytes(span(b,o,4)?.try_into().unwrap()) as usize)}
#[derive(Debug)]
pub struct Vbios<'a> {pub bytes:&'a [u8],pub prom_offset:usize,pub expansion:usize}
#[derive(Debug)]
pub struct Fwsec<'a> {pub descriptor:&'a [u8],pub image:&'a [u8],pub version:u8,pub offset:usize}
impl<'a> Vbios<'a> {
    pub fn parse(rom:&'a [u8])->Result<Self> {
        if rom.len()>0x100000 {return Err(Error::Bounds);}
        let start=if matches!(short(rom,0)?,0xaa55|0x4e56|0xbb77) {0} else {
            if word(rom,0)?!=0x4947564e {return Err(Error::Header {offset:0,value:word(rom,0)?});}
            let fixed=word(rom,4)?;
            match (fixed>>8)&255 {
                1|2=>word(rom,((fixed>>16)&0x7fff)+4)?,
                3=>{let directory=word(rom,word(rom,8)?&0xfffff)?.checked_add(4096).ok_or(Error::Bounds)?;
                    if word(rom,directory)?!=0x44524652 {return Err(Error::Header {offset:directory,value:word(rom,directory)?});} word(rom,directory+8)?},
                _=>return Err(Error::Header {offset:4,value:fixed}),
            }
        };
        if start%4!=0 || !matches!(short(rom,start)?,0xaa55|0x4e56|0xbb77) {return Err(Error::Header {offset:start,value:word(rom,start)?});}
        let mut cursor=start;let mut base=None;let mut extension=None;
        loop {
            let p=cursor.checked_add(short(rom,cursor+0x18)?).ok_or(Error::Bounds)?;
            if !matches!(word(rom,p)?,0x52494350|0x5344504e|0x53494752) {return Err(Error::Header {offset:p,value:word(rom,p)?});}
            let header_size=short(rom,p+0xa)?;
            if header_size<0x18 {return Err(Error::Layout);}
            let whole=short(rom,p+0x10)?;let mut blocks=whole;
            let mut last=byte(rom,p+0x15)?&128!=0;
            let ext=(p+header_size+15)&!15;
            if word(rom,ext)?==0x4544504e {
                if !matches!(short(rom,ext+4)?,0x100|0x101) {return Err(Error::Layout);}
                let n=short(rom,ext+6)?;
                if n<10 {return Err(Error::Layout);} span(rom,ext,n)?;
                blocks=short(rom,ext+8)?;
                if n>10 {last=byte(rom,ext+10)?&128!=0;} else if blocks<whole {last=false;}
            }
            if blocks==0 || blocks>whole {return Err(Error::Layout);}
            let end=cursor.checked_add(blocks*512).ok_or(Error::Bounds)?;
            span(rom,cursor,blocks*512)?;
            if p+header_size>end {return Err(Error::Bounds);}
            match byte(rom,p+0x14)? {
                0 if base.is_none()=>base=Some(blocks*512),
                0xe0 if extension.is_none()=>extension=Some(cursor-start),
                _=>(),
            }
            if last {return Ok(Self {bytes:span(rom,start,end-start)?,prom_offset:start,
                expansion:match (base,extension) {(Some(b),Some(e))=>e.checked_sub(b).ok_or(Error::Layout)?,_=>0}});}
            cursor=end;
        }
    }
    pub fn fwsec(&self)->Result<Fwsec<'a>> {
        let b=self.bytes;let mut bit=None;
        for (offset,signature) in b.windows(6).enumerate() {
            if signature!=[0xff,0xb8,b'B',b'I',b'T',0] {continue;}
            let n=byte(b,offset+8)? as usize;
            if n<12 {continue;}
            if span(b,offset,n)?.iter().fold(0u8,|a,v|a.wrapping_add(*v))!=0 {continue;}
            if bit.replace(offset).is_some() {return Err(Error::Ambiguous);}
        }
        let bit=bit.ok_or(Error::Missing)?;
        let header=byte(b,bit+8)? as usize;let stride=byte(b,bit+9)? as usize;
        let count=byte(b,bit+10)? as usize;
        if stride!=6 && stride!=8 {return Err(Error::Layout);}
        span(b,bit+header,stride*count)?;
        let mut found=None;
        for i in 0..count {
            let t=bit+header+i*stride;
            if byte(b,t)?!=0x70 || byte(b,t+1)?!=2 {continue;}
            let size=short(b,t+2)?;
            if size<4 {return Err(Error::Layout);}
            let ptr=if stride==6 {short(b,t+4)?} else {word(b,t+4)?};span(b,ptr,size)?;
            let table=self.expansion.checked_add(word(b,ptr)?).ok_or(Error::Bounds)?;
            let h=span(b,table,6)?;let hs=h[1] as usize;let es=h[2] as usize;let count=h[3] as usize;
            if h[0]!=1 || hs<6 || es<6 {return Err(Error::Layout);}
            span(b,table,hs+es*count)?;
            for j in 0..count {
                let e=table+hs+j*es;
                if !matches!(byte(b,e)?,5|0x85) {continue;}
                let offset=self.expansion.checked_add(word(b,e+2)?).ok_or(Error::Bounds)?;
                let desc=word(b,offset)?;let version=((desc>>8)&255) as u8;let size=desc>>16;
                if desc&1==0 || !matches!((version,size),(2,60..)|(3,44..)) {return Err(Error::Layout);}
                let descriptor=span(b,offset,size)?;
                let image=span(b,offset+size,word(descriptor,4)?)?;
                if image.is_empty() {return Err(Error::Layout);}
                if found.is_some() {return Err(Error::Ambiguous);}
                found=Some(Fwsec {descriptor,image,version,offset});
            }
        }
        found.ok_or(Error::Missing)
    }
}
