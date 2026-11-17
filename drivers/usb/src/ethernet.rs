//! CDC Ethernet/RNDIS topology and CPU-side framing. Enumeration alone does
//! not publish a NIC; the class owner must configure and retain its transfers.
use crate::{Error,Result,configuration::{Configuration,Endpoint,Transfer}};
pub mod rndis;
pub mod setup;
pub mod transmit;
pub mod receive;
pub mod channel;
pub mod session;
pub mod service;
pub mod directory;
pub mod connection;
pub mod deferred;
/// Runtime selection; explicit modes must not silently fall back.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Selection {Auto,Cdc,Rndis}
impl Selection {
    pub fn parse(bytes:&[u8])->Result<Self>{match bytes{b"auto\n"=>Ok(Self::Auto),b"cdc\n"=>Ok(Self::Cdc),b"rndis\n"=>Ok(Self::Rndis),_=>Err(Error::Descriptor)}}
    pub fn accepts(self,mode:Mode)->bool{match self{Self::Auto=>true,Self::Cdc=>matches!(mode,Mode::Cdc{..}),Self::Rndis=>matches!(mode,Mode::Rndis)}}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Mode {Cdc{mac_string:u8,max_segment:u16},Rndis}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Interface {pub control:u8,pub data:u8,pub alternate:u8,pub notification:Endpoint,pub input:Endpoint,pub output:Endpoint,pub mode:Mode}
impl Interface {
    pub fn parse(c:&Configuration<'_>,number:u8)->Result<Self>{
        let control=c.interface(number,0).ok_or(Error::Descriptor)?;
        let cdc=match (control.class,control.subclass,control.protocol){(2,6,0)=>true,(2,2,255)=>false,_=>return Err(Error::Unsupported)};
        if control.endpoints.len()!=1{return Err(Error::Descriptor);}
        let notification=control.endpoints[0];
        if !notification.incoming() || notification.transfer!=Transfer::Interrupt || notification.attributes!=3 || notification.transactions!=1 || notification.packet<8{return Err(Error::Descriptor);}
        let mut header=false;let mut data=None;let mut ethernet=None;let mut call_data=None;let mut acm=false;
        for d in &control.extra {
            if d[1]!=0x24{continue;}if d.len()<3{return Err(Error::Descriptor);}
            match d[2] {
                0=>{if header || d.len()!=5 || d[4]!=1{return Err(Error::Descriptor);}header=true;},
                6=>{if data.is_some() || d.len()!=5 || d[3]!=number || d[4]==number{return Err(Error::Descriptor);}data=Some(d[4]);},
                15=>{if ethernet.is_some() || d.len()!=13 || d[3]==0{return Err(Error::Descriptor);}
                    let max_segment=u16::from_le_bytes([d[8],d[9]]);
                    if usize::from(max_segment)<aluminos_net::MAX_FRAME_LEN{return Err(Error::Unsupported);}
                    ethernet=Some(Mode::Cdc{mac_string:d[3],max_segment});},
                // RNDIS's ACM descriptors are not serial-port admission.
                1 if !cdc=>{if d.len()!=5 || call_data.is_some(){return Err(Error::Descriptor);}call_data=Some(d[4]);},
                2 if !cdc=>{if d.len()!=4 || acm{return Err(Error::Descriptor);}acm=true;},
                _=>return Err(Error::Unsupported),
            }
        }
        if !header{return Err(Error::Descriptor);}let data=data.ok_or(Error::Descriptor)?;
        if call_data.is_some_and(|n|n!=data){return Err(Error::Descriptor);}
        let idle=c.interface(data,0).ok_or(Error::Descriptor)?;
        if (idle.class,idle.subclass,idle.protocol)!=(10,0,0){return Err(Error::Descriptor);}
        let mut candidates=c.interfaces.iter().filter(|i|i.number==data && i.endpoints.len()==2);
        let active=candidates.next().ok_or(Error::Descriptor)?;
        if candidates.next().is_some() || (active.class,active.subclass,active.protocol)!=(10,0,0){return Err(Error::Descriptor);}
        if cdc {if !idle.endpoints.is_empty() || active.alternate==0{return Err(Error::Descriptor);}}
        else if active.alternate!=0 || ethernet.is_some(){return Err(Error::Descriptor);}
        let input=*active.endpoints.iter().find(|e|e.incoming()).ok_or(Error::Descriptor)?;
        let output=*active.endpoints.iter().find(|e|!e.incoming()).ok_or(Error::Descriptor)?;
        if [input,output].iter().any(|e|e.transfer!=Transfer::Bulk || e.attributes!=2 || e.transactions!=1 || e.companion.is_some_and(|x|x.attributes!=0)){return Err(Error::Unsupported);}
        Ok(Self{control:number,data,alternate:active.alternate,notification,input,output,mode:if cdc{ethernet.ok_or(Error::Descriptor)?}else{Mode::Rndis}})
    }
    pub fn packet_filter(self,filter:u16)->Result<[u8;8]>{
        if !matches!(self.mode,Mode::Cdc{..}) || filter&!0x1f!=0{return Err(Error::Bounds);}
        let f=filter.to_le_bytes();Ok([0x21,0x43,f[0],f[1],self.control,0,0,0])
    }
}
pub fn mac(bytes:&[u8])->Result<aluminos_net::MacAddress>{
    let address:[u8;6]=bytes.try_into().map_err(|_|Error::Descriptor)?;
    if address[0]&1!=0 || address==[0;6]{return Err(Error::Descriptor);}Ok(aluminos_net::MacAddress(address))
}
pub fn mac_string(bytes:&[u8])->Result<aluminos_net::MacAddress>{
    if bytes.len()!=26 || bytes[0]!=26 || bytes[1]!=3{return Err(Error::Descriptor);}
    fn digit(n:u8)->Result<u8>{match n{b'0'..=b'9'=>Ok(n-b'0'),b'a'..=b'f'=>Ok(n-b'a'+10),b'A'..=b'F'=>Ok(n-b'A'+10),_=>Err(Error::Descriptor)}}
    let mut address=[0;6];
    for (index,out) in address.iter_mut().enumerate(){let at=2+index*4;if bytes[at+1]!=0 || bytes[at+3]!=0{return Err(Error::Descriptor);}*out=digit(bytes[at])?*16+digit(bytes[at+2])?;}
    mac(&address)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Notification {Connection{interface:u16,up:bool},Speed{interface:u16,downstream:u32,upstream:u32}}
pub fn notification(bytes:&[u8])->Result<Notification>{
    if bytes.len()<8 || bytes[0]!=0xa1{return Err(Error::Completion);}
    let value=u16::from_le_bytes([bytes[2],bytes[3]]);let interface=u16::from_le_bytes([bytes[4],bytes[5]]);
    let length=usize::from(u16::from_le_bytes([bytes[6],bytes[7]]));if bytes.len()!=8+length{return Err(Error::Completion);}
    match bytes[1]{
        0 if length==0 && value<=1=>Ok(Notification::Connection{interface,up:value!=0}),
        0x2a if length==8 && value==0=>Ok(Notification::Speed{interface,downstream:u32::from_le_bytes(bytes[8..12].try_into().unwrap()),upstream:u32::from_le_bytes(bytes[12..16].try_into().unwrap())}),
        _=>Err(Error::Completion),
    }
}
