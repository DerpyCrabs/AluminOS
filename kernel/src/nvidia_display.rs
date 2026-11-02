//! Numeric display capabilities from NVIDIA's MIT R615 ctrl0073 wire structs.
//! These records grant no register, connector, routing or memory ownership.
#![forbid(unsafe_code)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error {Length,Identity,Signal,Clock}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Signal {Tmds,DisplayPort}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct OutputCaps {
    pub display:u32,
    pub signal:Signal,
    pub resource_type:u32,
    pub resource_index:u32,
    pub protocol:u32,
    pub dcb_index:u32,
    pub pixel_clock_limit_hz:u32,
    pub dongle_flags:u32,
    pub dongle_clock_hz:u32,
}
fn word(bytes:&[u8],offset:usize)->u32 {u32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap())}
fn identity(bytes:&[u8],len:usize,id:u32)->Result<(),Error> {
    if bytes.len()!=len {return Err(Error::Length);}
    if id.count_ones()!=1 || word(bytes,0)!=0 || word(bytes,4)!=id {return Err(Error::Identity);}
    Ok(())
}
impl OutputCaps {
    pub fn decode(id:u32,dfp:&[u8],clock:&[u8],resource:&[u8],dongle:Option<&[u8]>)->Result<Self,Error> {
        identity(dfp,16,id)?;identity(clock,20,id)?;identity(resource,56,id)?;
        let signal=match word(dfp,8)&7 {0=>Signal::Tmds,3=>Signal::DisplayPort,_=>return Err(Error::Signal)};
        // This machine has no SLI video bridge: use OR limit, not the combined field.
        let mut limit=word(clock,12).checked_mul(1000).filter(|v|*v!=0).ok_or(Error::Clock)?;
        let mut dongle_flags=0;let mut dongle_clock_hz=0;
        if signal==Signal::Tmds {
            let d=dongle.ok_or(Error::Length)?;identity(d,16,id)?;
            dongle_flags=word(d,8);dongle_clock_hz=word(d,12);
            if dongle_flags&2!=0 {
                let kind=(dongle_flags>>4)&15;
                let adapter_limit=match (kind,dongle_flags&0x100!=0) {
                    (0,_)|(1,false)=>165_000_000, // DP dual-mode type 1 / DVI specification
                    (1,true)=>dongle_clock_hz,
                    _=>return Err(Error::Signal),
                };
                if adapter_limit==0 {return Err(Error::Clock);}
                limit=limit.min(adapter_limit);
            }
        } else if dongle.is_some() {return Err(Error::Signal);}
        Ok(Self {display:id,signal,resource_index:word(resource,8),resource_type:word(resource,12),
            protocol:word(resource,16),dcb_index:word(resource,36),pixel_clock_limit_hz:limit,
            dongle_flags,dongle_clock_hz})
    }
}
