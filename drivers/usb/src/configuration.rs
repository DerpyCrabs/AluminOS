//! Validated configuration topology shared by USB class drivers.
//! Descriptor bytes stay borrowed; bounded metadata owns no device resources.
use alloc::vec::Vec;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer { Control, Isochronous, Bulk, Interrupt }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Companion { pub burst: u8, pub attributes: u8, pub bytes_per_interval: u16 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: u8,
    pub transfer: Transfer,
    pub attributes: u8,
    pub packet: u16,
    pub transactions: u8,
    pub interval: u8,
    pub refresh: u8, pub sync_address: u8,
    pub companion: Option<Companion>,
}
impl Endpoint {
    pub fn incoming(self) -> bool { self.address & 0x80 != 0 }
    pub fn context_index(self) -> u8 { (self.address & 15)*2 + u8::from(self.incoming()) }
    fn parse(d: &[u8], alternate: u8) -> Result<Self> {
        if !matches!(d.len(),7|9) || d[2]&0x70!=0 || d[2]&15==0 { return Err(Error::Descriptor); }
        let raw=u16::from_le_bytes([d[4],d[5]]);
        let transfer=match d[3]&3 { 0=>Transfer::Control,1=>Transfer::Isochronous,2=>Transfer::Bulk,_=>Transfer::Interrupt };
        let transactions=((raw>>11)&3) as u8;
        let packet=raw&0x7ff;
        let zero_bandwidth = transfer == Transfer::Isochronous && alternate == 0 && raw == 0;
        if raw&0xe000!=0 || transactions==3 || (packet==0 && !zero_bandwidth) || packet>1024
            || (transactions!=0 && matches!(transfer,Transfer::Control|Transfer::Bulk))
            || (matches!(transfer,Transfer::Isochronous|Transfer::Interrupt) && d[6]==0) {
            return Err(Error::Descriptor);
        }
        Ok(Self {address:d[2],transfer,attributes:d[3],packet,transactions:transactions+1,interval:d[6],refresh:d.get(7).copied().unwrap_or(0),sync_address:d.get(8).copied().unwrap_or(0),companion:None})
    }
    fn attach(&mut self,d:&[u8])->Result<()> {
        if d.len()!=6 || self.companion.is_some() || d[2]>15 || self.transactions!=1 { return Err(Error::Descriptor); }
        let c=Companion {burst:d[2],attributes:d[3],bytes_per_interval:u16::from_le_bytes([d[4],d[5]])};
        match self.transfer {
            Transfer::Bulk if c.attributes>16 || c.bytes_per_interval!=0=>return Err(Error::Descriptor),
            Transfer::Interrupt if c.attributes!=0=>return Err(Error::Descriptor),
            Transfer::Isochronous if c.attributes>2=>return Err(Error::Descriptor),
            Transfer::Control if c.burst!=0 || c.attributes!=0 || c.bytes_per_interval!=0=>return Err(Error::Descriptor),
            _=>{}
        }
        if matches!(self.transfer,Transfer::Interrupt|Transfer::Isochronous) {
            let mult=if self.transfer==Transfer::Isochronous {u32::from(c.attributes)+1}else{1};
            let maximum=u32::from(self.packet)*(u32::from(c.burst)+1)*mult;
            if c.bytes_per_interval==0 || u32::from(c.bytes_per_interval)>maximum {return Err(Error::Descriptor);}
        }
        self.companion=Some(c);Ok(())
    }
}

#[derive(Debug)]
pub struct Interface<'a> {
    pub number:u8, pub alternate:u8, pub class:u8, pub subclass:u8, pub protocol:u8,
    pub endpoints:Vec<Endpoint>,
    /// Class-specific descriptors, including HID, CDC and audio descriptors.
    /// Unknown descriptors remain available to the owning class driver.
    pub extra:Vec<&'a [u8]>,
    /// Unknown descriptors following an endpoint, with its actual address.
    pub endpoint_extra:Vec<(u8,&'a [u8])>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Association {pub first:u8,pub count:u8,pub class:u8,pub subclass:u8,pub protocol:u8}
#[derive(Debug)]
pub struct Configuration<'a> {
    pub value:u8, pub attributes:u8, pub max_power:u8,
    pub interfaces:Vec<Interface<'a>>, pub associations:Vec<Association>,
}
impl<'a> Configuration<'a> {
    pub fn parse(bytes:&'a [u8])->Result<Self> {
        if bytes.len()<9 || bytes.len()>65535 || bytes[0]!=9 || bytes[1]!=2
            || usize::from(u16::from_le_bytes([bytes[2],bytes[3]]))!=bytes.len()
            || bytes[4]==0 || bytes[5]==0 || bytes[7]&0x80==0 || bytes[7]&0x1f!=0 {return Err(Error::Descriptor);}
        let mut config=Self {value:bytes[5],attributes:bytes[7],max_power:bytes[8],interfaces:Vec::new(),associations:Vec::new()};
        let mut at=9;let mut expected=0;let mut addresses=0u32;
        let mut owners=[u16::MAX;32];let mut default_interfaces=[false;256];
        let mut companion_allowed=false;
        while at<bytes.len() {
            if at+2>bytes.len() {return Err(Error::Descriptor);}
            let len=usize::from(bytes[at]);
            if len<2 || len>bytes.len()-at {return Err(Error::Descriptor);}
            let d=&bytes[at..at+len];at+=len;
            match d[1] {
                4=>{
                    if len!=9 || d[4]>30 || config.interfaces.len()>=256 {return Err(Error::Descriptor);}
                    if config.interfaces.last().is_some_and(|i|i.endpoints.len()!=expected) {return Err(Error::Descriptor);}
                    if config.interfaces.iter().any(|i|i.number==d[2] && i.alternate==d[3]) {return Err(Error::Descriptor);}
                    if d[3]==0 {default_interfaces[usize::from(d[2])]=true;}
                    expected=usize::from(d[4]);addresses=0;
                    config.interfaces.push(Interface {number:d[2],alternate:d[3],class:d[5],subclass:d[6],protocol:d[7],endpoints:Vec::new(),extra:Vec::new(),endpoint_extra:Vec::new()});
                },
                5=>{
                    let i=config.interfaces.last_mut().ok_or(Error::Descriptor)?;
                    if i.endpoints.len()>=expected {return Err(Error::Descriptor);}
                    let ep=Endpoint::parse(d, i.alternate)?;let index=usize::from(ep.context_index());
                    if addresses&(1<<index)!=0 || (owners[index]!=u16::MAX && owners[index]!=u16::from(i.number)) {return Err(Error::Descriptor);}
                    addresses|=1<<index;owners[index]=u16::from(i.number);i.endpoints.push(ep);
                },
                48=>{
                    if !companion_allowed {return Err(Error::Descriptor);}
                    config.interfaces.last_mut().and_then(|i|i.endpoints.last_mut()).ok_or(Error::Descriptor)?.attach(d)?;
                },
                11=>{
                    if len!=8 || d[3]==0 || u16::from(d[2])+u16::from(d[3])>256 || config.associations.len()>=256 {return Err(Error::Descriptor);}
                    config.associations.push(Association {first:d[2],count:d[3],class:d[4],subclass:d[5],protocol:d[6]});
                },
                1|2=>return Err(Error::Descriptor),
                _=>{
                    let i=config.interfaces.last_mut().ok_or(Error::Descriptor)?;
                    if i.extra.len()>=256 {return Err(Error::Unsupported);}
                    i.extra.push(d);
                    if let Some(endpoint)=i.endpoints.last(){i.endpoint_extra.push((endpoint.address,d));}
                }
            }
            companion_allowed=d[1]==5;
        }
        if config.interfaces.last().is_none_or(|i|i.endpoints.len()!=expected)
            || default_interfaces.iter().filter(|v|**v).count()!=usize::from(bytes[4])
            || config.interfaces.iter().any(|i|!default_interfaces[usize::from(i.number)]) {return Err(Error::Descriptor);}
        let mut associated=[false;256];
        for a in &config.associations {
            for n in usize::from(a.first)..usize::from(a.first)+usize::from(a.count) {
                if !default_interfaces[n] || associated[n] {return Err(Error::Descriptor);}
                associated[n]=true;
            }
        }
        Ok(config)
    }
    pub fn interface(&self,number:u8,alternate:u8)->Option<&Interface<'a>> {
        self.interfaces.iter().find(|i|i.number==number && i.alternate==alternate)
    }
}
