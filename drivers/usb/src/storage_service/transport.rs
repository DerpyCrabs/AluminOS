//! Class transport ownership shared by all block clients and logical units.
use crate::{bot,uas,scsi,Result,Error,controller::{BulkToken,BulkTransport,Bus}};
pub(super) enum Protocol {
    Bot(bot::AsyncDevice<BulkToken>),
    Uas{device:uas::Device<BulkToken>,ticket:Option<uas::Ticket>},
}
impl Protocol {
    pub fn name(&self)->&'static str{match self{Self::Bot(_)=>"BOT",Self::Uas{..}=>"UAS"}}
    pub fn active(&self)->bool{match self{Self::Bot(d)=>d.active(),Self::Uas{device,..}=>device.active()!=0}}
    pub fn needs_recovery(&self)->bool{match self{Self::Bot(d)=>d.needs_recovery(),Self::Uas{device,..}=>device.needs_recovery()}}
    pub fn start<B:Bus>(&mut self,t:&mut BulkTransport<'_,B>,lun:u8,cdb:&[u8],data:bot::OwnedData)->Result<()> {
        match self {
            Self::Bot(d)=>d.start(t,lun,cdb,data),
            Self::Uas{device,ticket}=>{if ticket.is_some(){return Err(Error::Busy);}*ticket=Some(device.start(t,lun,cdb,data)?);Ok(())},
        }
    }
    pub fn poll<B:Bus>(&mut self,t:&mut BulkTransport<'_,B>)->Result<Option<bot::Reply>>{
        match self {
            Self::Bot(d)=>d.poll(t),
            Self::Uas{device,ticket}=>{
                let Some(reply)=device.poll(t,ticket.ok_or(Error::Bounds)?)? else{return Ok(None);};*ticket=None;
                if reply.qualifier!=0 || !matches!(reply.status,0|2){device.cancel_all(t)?;return Err(Error::Completion);}
                if reply.status==2 {
                    // UAS delivers autosense with status, not via REQUEST SENSE.
                    // Block clients receive a device error; no write is replayed.
                    scsi::Sense::parse(&reply.sense).map_err(|_|Error::Completion)?;return Err(Error::Completion);
                }
                Ok(Some(bot::Reply{completion:bot::Completion{status:bot::Status::Passed,processed:reply.processed as u32},data:reply.data}))
            },
        }
    }
    pub fn cancel<B:Bus>(&mut self,t:&mut BulkTransport<'_,B>)->Result<()> {
        match self{Self::Bot(d)=>d.cancel(t),Self::Uas{device,ticket}=>{device.cancel_all(t)?;*ticket=None;Ok(())}}
    }
    pub fn deadline<B:Bus>(&self,t:&BulkTransport<'_,B>)->Result<Option<u64>>{
        match self{Self::Bot(d)=>d.deadline(t),Self::Uas{device,ticket}=>match ticket{Some(k)=>device.deadline(t,*k),None=>Ok(None)}}
    }
    pub fn recover<B:Bus>(&mut self,t:&mut BulkTransport<'_,B>)->Result<()> {
        match self {Self::Bot(d)=>d.recover(t),Self::Uas{device,..}=>{
            let luns=device.recover(t)?;
            let result={let mut c=uas::Commands::new(device,t);luns.into_iter().try_for_each(|lun|scsi::test_unit_ready(&mut c,lun))};
            if let Err(e)=result{device.cancel_all(t)?;return Err(match e{scsi::Error::Transport(e)=>e,_=>Error::Completion});}Ok(())
        }}
    }
}
