//! USB Audio 1.0 synchronous PCM playback profiles. Parsing grants no DMA or
//! playback authority; the controller must separately qualify speed/scheduling.
pub mod session;
pub mod service;
pub mod directory;
pub mod consumer;
use crate::{Error,Result,configuration::{Configuration,Interface,Endpoint,Transfer}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Profile{pub control:u8,pub stream:u8,pub alternate:u8,pub feature:u8,pub channels:u8,pub sample_rate:u32,pub endpoint:Endpoint,controls:[u16;9]}
fn descriptor<'a>(interface:&Interface<'a>,kind:u8,subtype:u8)->Result<&'a[u8]>{
    let mut found=interface.extra.iter().copied().filter(|d|d.len()>=3 && d[1]==kind && d[2]==subtype);
    let one=found.next().ok_or(Error::Descriptor)?;
    if found.next().is_some(){return Err(Error::Descriptor);}Ok(one)
}
impl Profile{
    pub fn parse(config:&Configuration<'_>,control:u8,alternate:u8)->Result<Self>{
        let ac=config.interface(control,0).ok_or(Error::Descriptor)?;
        if (ac.class,ac.subclass)!=(1,1) || !matches!(ac.protocol,0|4){return Err(Error::Unsupported);}
        if !ac.endpoints.is_empty(){return Err(Error::Unsupported);}
        let header=descriptor(ac,0x24,1)?;
        if header.len()!=9 || header[7]!=1{return Err(Error::Unsupported);}
        if header[3..5]!=[0,1]{return Err(Error::Unsupported);}
        if usize::from(u16::from_le_bytes([header[5],header[6]]))!=ac.extra.iter().map(|d|d.len()).sum::<usize>(){return Err(Error::Descriptor);}
        if ac.extra.len()!=4{return Err(Error::Unsupported);}
        let input=descriptor(ac,0x24,2)?;let output=descriptor(ac,0x24,3)?;let feature=descriptor(ac,0x24,6)?;
        if input.len()!=12 || output.len()!=9 || feature.len()<7{return Err(Error::Descriptor);}
        if input[4..6]!=[1,1] || output[4..6]!=[1,3]{return Err(Error::Unsupported);}
        let ids=[input[3],output[3],feature[3]];
        if ids.contains(&0) || ids[0]==ids[1] || ids[0]==ids[2] || ids[1]==ids[2] || feature[4]!=input[3] || output[7]!=feature[3]{return Err(Error::Descriptor);}
        if !(1..=8).contains(&input[7]) || feature[5]!=2{return Err(Error::Unsupported);}
        if feature.len()!=7+2*(usize::from(input[7])+1){return Err(Error::Descriptor);}
        let mut controls=[0;9];for (n,bytes) in feature[6..feature.len()-1].chunks_exact(2).enumerate(){controls[n]=u16::from_le_bytes([bytes[0],bytes[1]]);}
        let stream=header[8];let idle=config.interface(stream,0).ok_or(Error::Descriptor)?;
        if (idle.class,idle.subclass,idle.protocol)!=(1,2,0) || !idle.endpoints.is_empty() || alternate==0{return Err(Error::Descriptor);}
        let active=config.interface(stream,alternate).ok_or(Error::Descriptor)?;
        if (active.class,active.subclass,active.protocol)!=(1,2,0) || active.endpoints.len()!=1{return Err(Error::Unsupported);}
        let general=descriptor(active,0x24,1)?;let format=descriptor(active,0x24,2)?;
        if general.len()!=7 || general[3]!=input[3]{return Err(Error::Descriptor);}
        if general[5..7]!=[1,0] || format.len()!=11 || format[3]!=1 || format[5..8]!=[2,16,1]{return Err(Error::Unsupported);}
        let channels=format[4];let sample_rate=u32::from_le_bytes([format[8],format[9],format[10],0]);
        if !matches!(channels,2|6|8) || channels>input[7] || sample_rate!=48000{return Err(Error::Unsupported);}
        let endpoint=active.endpoints[0];
        if endpoint.incoming() || endpoint.transfer!=Transfer::Isochronous || endpoint.attributes!=0x0d || endpoint.interval!=1 || endpoint.transactions!=1 || endpoint.companion.is_some() || endpoint.refresh!=0 || endpoint.sync_address!=0{return Err(Error::Unsupported);}
        if endpoint.packet!=u16::from(channels)*96{return Err(Error::Descriptor);}
        let extra=descriptor(active,0x25,1)?;
        if extra!=[7,0x25,1,0,0,0,0] || active.endpoint_extra.len()!=1 || active.endpoint_extra[0].0!=endpoint.address{return Err(Error::Descriptor);}
        Ok(Self{control,stream,alternate,feature:feature[3],channels,sample_rate,endpoint,controls})
    }
    pub fn select(self,enabled:bool)->[u8;8]{[1,11,if enabled{self.alternate}else{0},0,self.stream,0,0,0]}
    pub fn mute(self)->Result<[u8;8]>{if self.controls[0]&1==0{return Err(Error::Unsupported);}Ok([0x21,1,0,1,self.control,self.feature,1,0])}
    pub fn volume(self,channel:u8)->Result<[u8;8]>{if channel>self.channels || self.controls[usize::from(channel)]&2==0{return Err(Error::Unsupported);}Ok([0x21,1,channel,2,self.control,self.feature,2,0])}
}
