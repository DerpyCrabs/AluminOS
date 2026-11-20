//! USB Audio 1.0 synchronous PCM playback profiles. Parsing grants no DMA or
//! playback authority; the controller must separately qualify speed/scheduling.
pub mod session;
pub mod service;
pub mod directory;
pub mod consumer;
use crate::{Error,Result,configuration::{Configuration,Interface,Endpoint,Transfer}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Profile{pub control:u8,pub stream:u8,pub alternate:u8,pub feature:u8,pub channels:u8,pub sample_rate:u32,pub endpoint:Endpoint,frequency_control:bool,controls:[u16;9]}
fn descriptor<'a>(interface:&Interface<'a>,kind:u8,subtype:u8)->Result<&'a[u8]>{
    let mut found=interface.extra.iter().copied().filter(|d|d.len()>=3 && d[1]==kind && d[2]==subtype);
    let one=found.next().ok_or(Error::Descriptor)?;
    if found.next().is_some(){return Err(Error::Descriptor);}Ok(one)
}
/// Type-I PCM lists discrete frequencies as little-endian 24-bit values.
fn supports_pcm16(format: &[u8], rate: u32) -> Result<bool> {
    if format.len() < 8 || format[3] != 1 || format[5..7] != [2, 16] {
        return Err(Error::Unsupported);
    }
    let count = usize::from(format[7]);
    if count == 0 {
        return Err(Error::Unsupported);
    }
    if format.len() != 8 + count * 3 {
        return Err(Error::Descriptor);
    }
    Ok(format[8..].chunks_exact(3).any(|r| u32::from_le_bytes([r[0], r[1], r[2], 0]) == rate))
}

impl Profile{
    pub fn parse(config:&Configuration<'_>,control:u8,alternate:u8)->Result<Self>{
        let ac=config.interface(control,0).ok_or(Error::Descriptor)?;
        if (ac.class,ac.subclass)!=(1,1) || !matches!(ac.protocol,0|4){return Err(Error::Unsupported);}
        if !ac.endpoints.is_empty(){return Err(Error::Unsupported);}
        let header=descriptor(ac,0x24,1)?;
        if header.len()<9 || header.len()!=8+usize::from(header[7]) || header[3..5]!=[0,1]{return Err(Error::Descriptor);}
        if usize::from(u16::from_le_bytes([header[5],header[6]]))!=ac.extra.iter().map(|d|d.len()).sum::<usize>(){return Err(Error::Descriptor);}
        let mut ids=[false;256];
        for entity in ac.extra.iter().filter(|d|d.get(2)!=Some(&1)){
            let id=usize::from(*entity.get(3).ok_or(Error::Descriptor)?);
            if id==0 || ids[id]{return Err(Error::Descriptor);}
            ids[id]=true;
        }
        // Bind the playback chain by entity ID. Capture may have a separate
        // microphone, feature unit and selector on this same control interface.
        let output=ac.extra.iter().copied().find(|d|d.len()==9 && d[1..3]==[0x24,3] && d[4..6]==[1,3]).ok_or(Error::Unsupported)?;
        let feature=ac.extra.iter().copied().find(|d|d.len()>=7 && d[1..4]==[0x24,6,output[7]]).ok_or(Error::Descriptor)?;
        let input=ac.extra.iter().copied().find(|d|d.len()==12 && d[1..4]==[0x24,2,feature[4]] && d[4..6]==[1,1]).ok_or(Error::Descriptor)?;
        let width=usize::from(feature[5]);
        if !(1..=8).contains(&input[7]) || !(1..=2).contains(&width){return Err(Error::Unsupported);}
        if feature.len()!=7+width*(usize::from(input[7])+1){return Err(Error::Descriptor);}
        let mut controls=[0;9];
        for (n,bytes) in feature[6..feature.len()-1].chunks_exact(width).enumerate(){
            controls[n]=u16::from_le_bytes([bytes[0],bytes.get(1).copied().unwrap_or(0)]);
        }
        let stream=header[8..].iter().copied().find(|&id|config.interface(id,alternate)
            .and_then(|i|descriptor(i,0x24,1).ok()).and_then(|d|d.get(3))==Some(&input[3])).ok_or(Error::Descriptor)?;
        let idle=config.interface(stream,0).ok_or(Error::Descriptor)?;
        if (idle.class,idle.subclass,idle.protocol)!=(1,2,0) || !idle.endpoints.is_empty() || alternate==0{return Err(Error::Descriptor);}
        let active=config.interface(stream,alternate).ok_or(Error::Descriptor)?;
        if (active.class,active.subclass,active.protocol)!=(1,2,0) || active.endpoints.len()!=1{return Err(Error::Unsupported);}
        let general=descriptor(active,0x24,1)?;let format=descriptor(active,0x24,2)?;
        if general.len()!=7 || general[3]!=input[3]{return Err(Error::Descriptor);}
        if general[5..7]!=[1,0] || !supports_pcm16(format,48000)?{return Err(Error::Unsupported);}
        let channels=format[4];let sample_rate=48000;
        if !matches!(channels,2|6|8) || channels>input[7]{return Err(Error::Unsupported);}
        let endpoint=active.endpoints[0];
        if endpoint.incoming() || endpoint.transfer!=Transfer::Isochronous || !matches!(endpoint.attributes,0x09|0x0d) || endpoint.interval!=1 || endpoint.transactions!=1 || endpoint.companion.is_some() || endpoint.refresh!=0 || endpoint.sync_address!=0{return Err(Error::Unsupported);}
        if endpoint.packet<u16::from(channels)*96 || endpoint.packet>1023{return Err(Error::Descriptor);}
        let extra=descriptor(active,0x25,1)?;
        if !(extra==[7,0x25,1,0,0,0,0] || extra==[7,0x25,1,1,0,0,0]) || active.endpoint_extra.len()!=1 || active.endpoint_extra[0].0!=endpoint.address{return Err(Error::Descriptor);}
        Ok(Self{control,stream,alternate,feature:feature[3],channels,sample_rate,endpoint,frequency_control:extra[3]&1!=0,controls})
    }
    pub fn packet_bytes(self)->u16 {u16::from(self.channels)*96}
    pub fn frequency_request(self)->Option<[u8;8]> {self.frequency_control.then_some([0x22,1,0,1,self.endpoint.address,0,3,0])}
    pub fn select(self,enabled:bool)->[u8;8]{[1,11,if enabled{self.alternate}else{0},0,self.stream,0,0,0]}
    pub fn mute(self)->Result<[u8;8]>{if self.controls[0]&1==0{return Err(Error::Unsupported);}Ok([0x21,1,0,1,self.control,self.feature,1,0])}
    pub fn volume(self,channel:u8)->Result<[u8;8]>{if channel>self.channels || self.controls[usize::from(channel)]&2==0{return Err(Error::Unsupported);}Ok([0x21,1,channel,2,self.control,self.feature,2,0])}
}

/// One UAC1 PCM capture alternate. The streaming terminal must belong to
/// the control interface's collection, so a composite speaker cannot be
/// mistaken for the microphone even when their formats match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureProfile {
    pub stream: u8,
    pub alternate: u8,
    pub channels: u8,
    pub sample_rate: u32,
    pub endpoint: Endpoint,
    frequency_control: bool,
}

impl CaptureProfile {
    pub fn discover(config: &Configuration<'_>, control: u8) -> Result<alloc::vec::Vec<Self>> {
        let mut profiles = alloc::vec::Vec::new();
        for stream in &config.interfaces {
            if (stream.class,stream.subclass)!=(1,2) || stream.alternate==0
                || stream.endpoints.len()!=1 || !stream.endpoints[0].incoming()
                || stream.endpoints[0].transfer!=Transfer::Isochronous || stream.endpoints[0].attributes & 0x30 != 0 { continue; }
            let format=descriptor(stream,0x24,2)?;
            if format.len()<8 || format[3]!=1 || format[5..7]!=[2,16] || format[7]==0 {continue;}
            if format.len()!=8+3*usize::from(format[7]) {return Err(Error::Descriptor);}
            for bytes in format[8..].chunks_exact(3) {
                let rate=u32::from_le_bytes([bytes[0],bytes[1],bytes[2],0]);
                let profile=Self::parse(config,control,stream.number,stream.alternate,rate)?;
                if !profiles.contains(&profile) {profiles.push(profile);}
            }
        }
        Ok(profiles)
    }

    pub fn parse(config: &Configuration<'_>, control: u8, stream: u8, alternate: u8, rate: u32) -> Result<Self> {
        let ac = config.interface(control, 0).ok_or(Error::Descriptor)?;
        let active = config.interface(stream, alternate).ok_or(Error::Descriptor)?;
        if (ac.class, ac.subclass, ac.protocol) != (1, 1, 0)
            || (active.class, active.subclass, active.protocol) != (1, 2, 0)
            || alternate == 0 || active.endpoints.len() != 1 {
            return Err(Error::Unsupported);
        }
        let header = descriptor(ac, 0x24, 1)?;
        if header.len() < 9 || header[3..5] != [0, 1] || header.len() != 8 + usize::from(header[7])
            || !header[8..].contains(&stream) {
            return Err(Error::Descriptor);
        }
        let general = descriptor(active, 0x24, 1)?;
        if general.len() != 7 || general[5..7] != [1, 0] { return Err(Error::Unsupported); }
        let terminal = general[3];
        if !ac.extra.iter().any(|d| d.len() == 9 && d[1..6] == [0x24, 3, terminal, 1, 1]) {
            return Err(Error::Descriptor);
        }
        let format = descriptor(active, 0x24, 2)?;
        if rate == 0 || !supports_pcm16(format, rate)? || format[4] == 0 {
            return Err(Error::Unsupported);
        }
        let endpoint = active.endpoints[0];
        if !endpoint.incoming() || endpoint.transfer != Transfer::Isochronous {
            return Err(Error::Unsupported);
        }
        let extra = descriptor(active, 0x25, 1)?;
        if extra.len()!=7 || !active.endpoint_extra.iter().any(|(address,d)|*address==endpoint.address && *d==extra) {
            return Err(Error::Descriptor);
        }
        let frequency_control = extra[3] & 1 != 0;
        if !frequency_control && format[7]!=1 { return Err(Error::Unsupported); }
        Ok(Self { stream, alternate, channels: format[4], sample_rate: rate, endpoint, frequency_control })
    }
}

impl CaptureProfile {
    /// Called after the host has reserved the isochronous endpoint. A failed
    /// rate change releases the alternate before the caller retires its ring.
    pub fn activate(self, mut control: impl FnMut([u8;8], &mut [u8])->Result<usize>) -> Result<()> {
        let select = |alternate| [1,11,alternate,0,self.stream,0,0,0];
        if control(select(self.alternate), &mut [])? != 0 {return Err(Error::Completion);}
        if self.frequency_control {
            let request=[0x22,1,0,1,self.endpoint.address,0,3,0];
            let mut rate=self.sample_rate.to_le_bytes();
            let result=control(request,&mut rate[..3]).and_then(|n|if n==3 {Ok(())} else {Err(Error::Completion)});
            if let Err(e)=result {
                if control(select(0),&mut [])? != 0 {return Err(Error::Completion);}
                return Err(e);
            }
        }
        Ok(())
    }
}
