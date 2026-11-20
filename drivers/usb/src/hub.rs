//! USB hub descriptors, interrupt bitmaps and class control requests.
use crate::{Error,Result,configuration::{Configuration,Transfer}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Interface {pub configuration:u8,pub endpoint:u8,pub packet:u16,pub interval:u8}
impl Interface {
    pub fn parse(bytes:&[u8])->Result<Self> {
        let config=Configuration::parse(bytes)?;let mut found=None;
        for i in &config.interfaces {
            if i.alternate!=0 || i.class!=9 {continue;}
            if i.subclass!=0 || i.protocol>3 || i.endpoints.len()!=1 {return Err(Error::Unsupported);}
            let e=i.endpoints[0];
            if !e.incoming() || e.transfer!=Transfer::Interrupt || e.packet>64 || e.transactions!=1 {return Err(Error::Unsupported);}
            if found.replace(Self{configuration:config.value,endpoint:e.address,packet:e.packet,interval:e.interval}).is_some(){return Err(Error::Unsupported);}
        }
        found.ok_or(Error::Unsupported)
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Descriptor {pub ports:u8,pub characteristics:u16,pub power_good_ns:u64}
impl Descriptor {
    /// QEMU 8.2's eight-port model omits the reserved bit-zero byte from
    /// PortPwrCtrlMask sizing (ceil(ports/8), rather than ceil((ports+1)/8)).
    /// Call only after matching its device identity; general parsing stays strict.
    pub fn qemu_length(header:&[u8])->Result<usize> {
        if header.len()>=7 && header[0]==10 && header[1]==0x29 && header[2]==8 {Ok(10)}else{Self::length(header)}
    }
    pub fn parse_qemu(bytes:&[u8])->Result<Self> {
        if bytes.len()==10 && Self::qemu_length(bytes)?==10 {
            let mut normalized=[255;11];normalized[..10].copy_from_slice(bytes);normalized[0]=11;
            Self::parse(&normalized)
        }else{Self::parse(bytes)}
    }
    pub fn length(header:&[u8])->Result<usize> {
        if header.len()<7 || !matches!(header[1],0x29|0x2a) {return Err(Error::Descriptor);}
        if header[2]==0 || header[2]>15 {return Err(Error::Unsupported);}
        let size=if header[1]==0x2a {12} else {7+2*(usize::from(header[2])+1).div_ceil(8)};
        if usize::from(header[0])!=size {return Err(Error::Descriptor);}Ok(size)
    }
    pub fn parse(bytes:&[u8])->Result<Self> {
        if bytes.len()!=Self::length(bytes)? {return Err(Error::Descriptor);}
        let characteristics=u16::from_le_bytes([bytes[3],bytes[4]]);
        if characteristics&0xff00!=0 || characteristics&3==3 || (characteristics>>3)&3==3 {return Err(Error::Descriptor);}
        Ok(Self{ports:bytes[2],characteristics,power_good_ns:u64::from(bytes[5])*2_000_000})
    }
    pub fn bitmap_bytes(self)->usize {(usize::from(self.ports)+1).div_ceil(8)}
    pub fn changes(self,bytes:&[u8])->Result<u16> {
        let used = self.bitmap_bytes();
        if bytes.len() < used || bytes[used..].iter().any(|&byte| byte != 0) {
            return Err(Error::Descriptor);
        }
        let bytes = &bytes[..used];
        let bits=u16::from(bytes[0])|if bytes.len()==2{u16::from(bytes[1])<<8}else{0};
        if u32::from(bits)>> (u32::from(self.ports)+1)!=0 {return Err(Error::Descriptor);}Ok(bits)
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct PortStatus {pub status:u16,pub changes:u16, superspeed:bool}
impl PortStatus {
    pub fn parse(bytes:&[u8])->Result<Self> {
        if bytes.len()!=4 {return Err(Error::Descriptor);}
        let status=u16::from_le_bytes([bytes[0],bytes[1]]);let changes=u16::from_le_bytes([bytes[2],bytes[3]]);
        if status&0xe000!=0 || changes&!0x1f!=0 || status&0x600==0x600 {return Err(Error::Descriptor);}
        Ok(Self{status,changes,superspeed:false})
    }
    pub fn parse_superspeed(bytes:&[u8])->Result<Self> {
        let [lo,hi,clo,chi] = *<&[u8;4]>::try_from(bytes).map_err(|_|Error::Descriptor)?;
        let status=u16::from_le_bytes([lo,hi]);
        let changes=u16::from_le_bytes([clo,chi]);
        if status & 0xe004 != 0 || changes & !0xf9 != 0 {return Err(Error::Descriptor);}
        Ok(Self{status,changes,superspeed:true})
    }
    pub fn connected(self)->bool {self.status&1!=0}
    pub fn ready(self)->bool {if self.superspeed {self.status & 0x3ff == 0x203} else {self.status&0x11f==0x103}}
    pub fn speed(self)->Result<u8> {
        if !self.connected(){return Err(Error::Disconnected);}
        if self.superspeed {return if self.status & 0x1c00 == 0 {Ok(4)} else {Err(Error::Unsupported)};}
        Ok(if self.status&0x200!=0 {2}else if self.status&0x400!=0 {3}else{1})
    }
    pub fn clear_requests(self,port:u8)->Result<alloc::vec::Vec<[u8;8]>> {
        check_port(port)?;
        if self.superspeed {
            return Ok([(0,16),(3,19),(4,20),(5,29),(6,25),(7,26)].into_iter()
                .filter(|(bit,_)| self.changes & (1<<bit) != 0)
                .map(|(_,feature)| [0x23,1,feature,0,port,0,0,0]).collect());
        }
        Ok((0..5).filter(|bit|self.changes&(1<<bit)!=0).map(|bit|[0x23,1,16+bit,0,port,0,0,0]).collect())
    }
}
fn check_port(port:u8)->Result<()> {if (1..=15).contains(&port){Ok(())}else{Err(Error::Bounds)}}
pub fn descriptor(length:u8)->[u8;8] {[0xa0,6,0,0x29,0,0,length,0]}
pub fn status(port:u8)->Result<[u8;8]> {check_port(port)?;Ok([0xa3,0,0,0,port,0,4,0])}
pub fn power(port:u8)->Result<[u8;8]> {check_port(port)?;Ok([0x23,3,8,0,port,0,0,0])}
pub fn reset(port:u8)->Result<[u8;8]> {check_port(port)?;Ok([0x23,3,4,0,port,0,0,0])}
