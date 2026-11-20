//! Full- and high-speed isochronous transfers. This module only validates wire
//! records: the controller retains DMA and must fence cancellation separately.
use crate::{Error,Result,ring::Trb};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Schedule{Asap,Frame(u16)}
/// One service interval, one packet, one completion. No burst fields, chaining,
/// immediate-data or suppressed-event flags are valid for this profile.
pub fn full_speed_out(address:u64,bytes:usize,max_packet:u16,schedule:Schedule)->Result<Trb>{
    if max_packet==0 || max_packet>1023 || bytes==0 || bytes>usize::from(max_packet){return Err(Error::Bounds);}
    interval_trb(address,bytes,schedule,0)
}

fn interval_trb(address:u64,bytes:usize,schedule:Schedule,flags:u32)->Result<Trb> {
    let end=address.checked_add(bytes as u64-1).ok_or(Error::Bounds)?;
    if address>>16!=end>>16{return Err(Error::Bounds);}
    let timing=match schedule{Schedule::Asap=>1<<31,Schedule::Frame(frame) if frame<2048=>u32::from(frame)<<20,_=>return Err(Error::Bounds)};
    Ok(Trb::new(5,address,bytes as u32,(1<<5)|timing|flags))
}
/// Receive up to the endpoint's negotiated capacity. Short packets carry
/// valid audio samples and must wake the consumer with their actual length.
pub fn full_speed_in(address:u64, max_packet:u16, schedule:Schedule)->Result<Trb> {
    let mut trb=full_speed_out(address,usize::from(max_packet),max_packet,schedule)?;
    trb.control |= 1 << 2; // Interrupt on Short Packet
    Ok(trb)
}
/// One high-speed IN service interval, including high-bandwidth endpoints.
pub fn high_speed_in(address:u64,packet:u16,transactions:u8,schedule:Schedule)->Result<Trb> {
    if !(1..=1024).contains(&packet) || !(1..=3).contains(&transactions) {return Err(Error::Bounds);}
    let bytes=usize::from(packet)*usize::from(transactions);
    interval_trb(address,bytes,schedule,(1<<2)|(u32::from(transactions-1)<<16))
}
/// Completion identity is the submitted ring TRB, never the payload address.
/// Calling receipt does not release memory or authorize retrying audio samples.
#[derive(Clone,Copy,Debug)]
pub struct Pending{trb:u64,bytes:u16,slot:u8,endpoint:u8}
impl Pending{
    pub fn new(trb:u64,bytes:u16,slot:u8,endpoint:u8)->Result<Self>{
        if bytes>1023 || endpoint%2!=0 {return Err(Error::Bounds);}
        Self::transfer(trb,bytes,slot,endpoint)
    }
    fn transfer(trb:u64,bytes:u16,slot:u8,endpoint:u8)->Result<Self> {
        if trb%16!=0 || bytes==0 || bytes>3072 || slot==0 || !(2..=31).contains(&endpoint) {return Err(Error::Bounds);}
        Ok(Self{trb,bytes,slot,endpoint})
    }
    pub fn input(trb:u64,capacity:u16,slot:u8,endpoint:u8)->Result<Self> {
        if endpoint%2==0 {return Err(Error::Bounds);}
        Self::transfer(trb,capacity,slot,endpoint)
    }
    pub fn receipt(self,event:Trb)->Result<u16>{
        if event.kind()!=32 || event.parameter!=self.trb || event.slot()!=self.slot || event.endpoint()!=self.endpoint || event.control&(1<<2)!=0{return Err(Error::Completion);}
        let residual=event.status&0xff_ffff;
        if residual>u32::from(self.bytes){return Err(Error::Completion);}
        match event.completion(){
            1 if residual==0=>Ok(self.bytes),
            13 if self.endpoint%2==1 => Ok(self.bytes-residual as u16),
            4 if self.endpoint%2==1 => Err(Error::IsochronousTransaction),
            6=>Err(Error::Stall),
            23=>Err(Error::Timeout), // Missed Service Error; never replay it.
            _=>Err(Error::Completion),
        }
    }
}
