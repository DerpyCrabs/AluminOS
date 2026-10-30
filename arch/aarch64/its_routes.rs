//! Bounded ITS table/event accounting. Numeric state grants no MMIO authority.
#![forbid(unsafe_code)]
use aluminos_platform::Error;
const SOURCES: usize = 16;
#[derive(Clone, Copy)]
struct Device { id: u32, next: u32 }
pub(super) struct Routes {
    devices: [Device; SOURCES],
    count: usize,
    capacity: usize,
    events: u32,
    stride: usize,
    device_capacity: u64,
}
impl Routes {
    pub(super) fn new(primary: u32, event_bits: u8, entry_bytes: u64,
        itt_bytes: usize, device_capacity: u64) -> Result<Self, Error> {
        if !(1..=13).contains(&event_bits) || !(1..=16).contains(&entry_bytes)
            || u64::from(primary)>=device_capacity {return Err(Error::InvalidResource);}
        let events=1u32<<event_bits;
        let stride=((u64::from(events)*entry_bytes+255)&!255) as usize;
        let capacity=SOURCES.min(itt_bytes/stride).min((8192/events) as usize);
        if capacity==0 {return Err(Error::InvalidResource);}
        let mut devices=[Device{id:0,next:0};SOURCES];devices[0].id=primary;
        Ok(Self{devices,count:1,capacity,events,stride,device_capacity})
    }
    /// Reserve before hardware publication. Slots are never removed or reused,
    /// including after a failed MAPD; the controller must retain failure state.
    pub(super) fn reserve_device(&mut self,device:u32)->Result<(usize,usize),Error> {
        if u64::from(device)>=self.device_capacity
            || self.devices[..self.count].iter().any(|s|s.id==device) {return Err(Error::InvalidResource);}
        if self.count==self.capacity {return Err(Error::Busy);}
        let slot=self.count;self.count+=1;self.devices[slot]=Device{id:device,next:0};
        Ok((slot,slot*self.stride))
    }
    pub(super) fn reserve_event(&mut self,slot:usize)->Result<(u32,u32,u32),Error> {
        if slot>=self.count {return Err(Error::InvalidResource);}
        let source=&mut self.devices[slot];
        if source.next==self.events {return Err(Error::Busy);}
        let event=source.next;source.next+=1;
        Ok((source.id,event,8192+slot as u32*self.events+event))
    }
    pub(super) fn owner(&self,id:u32)->Result<(u32,u32,usize),Error> {
        let offset=id.checked_sub(8192).filter(|&n|n<8192).ok_or(Error::InvalidInterrupt)?;
        let slot=(offset/self.events) as usize;let event=offset%self.events;
        if slot>=self.count || event>=self.devices[slot].next {return Err(Error::InvalidInterrupt);}
        Ok((self.devices[slot].id,event,offset as usize))
    }
}
