//! xHCI control TD construction and completion ownership.
use crate::{Error, Result, ring::Trb};

#[derive(Clone, Copy, Debug)]
pub struct ControlTd {
    pub setup:Trb, pub data:Option<Trb>, pub status:Trb,
    pub length:usize, pub incoming:bool,
}
impl ControlTd {
    pub fn new(setup:[u8;8],address:u64,capacity:usize)->Result<Self> {
        let length=usize::from(u16::from_le_bytes([setup[6],setup[7]]));
        let incoming=setup[0]&0x80!=0;
        // One bounded data TRB; larger/multi-segment transfers need a separate
        // builder. No TRB may describe bytes across a 64 KiB boundary.
        if length>capacity || address.checked_add(length as u64).is_none()
            || length>0x10000-(address as usize&0xffff) {return Err(Error::Bounds);}
        let transfer_type=if length==0 {0}else if incoming {3}else{2};
        Ok(Self {
            setup:Trb::new(2,u64::from_le_bytes(setup),8,(1<<6)|(transfer_type<<16)),
            data:(length!=0).then(||Trb::new(3,address,length as u32,if incoming {(1<<16)|(1<<2)}else{0})),
            status:Trb::new(4,0,0,(1<<5)|if length==0 || !incoming {1<<16}else{0}),
            length,incoming,
        })
    }
    pub fn entries(self)->usize {if self.data.is_some(){3}else{2}}
}

#[derive(Debug)]
pub struct PendingControl {
    slot:u8, setup:u64, data:Option<u64>, status:u64,
    length:usize, incoming:bool, short:Option<usize>, finished:bool,
}
impl PendingControl {
    pub fn new(slot:u8,td:ControlTd,setup:u64,data:Option<u64>,status:u64)->Result<Self> {
        if slot==0 || setup%16!=0 || status%16!=0 || setup==status
            || data.is_some()!=td.data.is_some()
            || data.is_some_and(|a|a%16!=0 || a==setup || a==status) {return Err(Error::Bounds);}
        Ok(Self {slot,setup,data,status,length:td.length,incoming:td.incoming,short:None,finished:false})
    }
    /// Late notifications during Stop/Reset cannot retire this TD, including
    /// a Status event arriving between Stop and Set TR Dequeue.
    pub(crate) fn during_stop(&self, event: Trb) -> Result<()> {
        if event.slot() != self.slot || event.control & 4 != 0
            || ![Some(self.setup),self.data,Some(self.status)].contains(&Some(event.parameter)) {
            return Err(Error::Completion);
        }
        let residual = (event.status & 0x00ff_ffff) as usize;
        match event.completion() {
            26..=28 | 4 | 6 => Ok(()),
            1 if event.parameter == self.status && residual == 0 => Ok(()),
            13 if self.incoming && Some(event.parameter) == self.data && residual <= self.length => Ok(()),
            _ => Err(Error::Completion),
        }
    }

    /// Short data completion does not release the TD: its status stage must
    /// complete too. Errors retain all entries until endpoint recovery/reset.
    pub fn accept(&mut self,event:Trb)->Result<Option<Result<usize>>> {
        if self.finished || event.kind()!=32 || event.slot()!=self.slot || event.endpoint()!=1
            || event.control&4!=0 || ![Some(self.setup),self.data,Some(self.status)].contains(&Some(event.parameter)) {
            return Err(Error::Completion);
        }
        match event.completion() {
            13=>{
                let residual=(event.status&0x00ff_ffff) as usize;
                if !self.incoming || self.data!=Some(event.parameter) || residual>self.length || self.short.is_some() {
                    return Err(Error::Completion);
                }
                self.short=Some(self.length-residual);Ok(None)
            },
            1=>{
                if event.parameter!=self.status || event.status&0x00ff_ffff!=0 {return Err(Error::Completion);}
                self.finished=true;Ok(Some(Ok(self.short.unwrap_or(self.length))))
            },
            26..=28=>Err(Error::Completion),
            6=>{self.finished=true;Ok(Some(Err(Error::Stall)))},
            _=>{self.finished=true;Ok(Some(Err(Error::Completion)))},
        }
    }
}
