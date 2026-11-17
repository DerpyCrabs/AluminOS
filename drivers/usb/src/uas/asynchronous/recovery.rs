//! Bounded class recovery after all ordinary transfer ownership is fenced.
//! LUN reset alone does not discard already queued status IUs. HighSpeed uses
//! its ordered response as a barrier; SuperSpeed drains each used status stream
//! to a transport timeout before allowing that tag to be reused.
use super::*;
use crate::uas::{task,Task};
impl<K:Copy> Device<K> {
    /// Returns the reset LUNs so the SCSI owner can clear UNIT ATTENTION with
    /// bounded TEST UNIT READY probes. Never retries the failed data command.
    /// A failed management transaction requires disconnect/device reset; it
    /// must not be retried using an ambiguous response on the reserved tag.
    pub fn recover<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<Vec<u8>>{
        if self.recovery_broken{return Err(Error::Controller);}
        self.cancel_all(t)?;
        let luns:Vec<_>=self.luns.iter().enumerate().filter_map(|(n,used)|used.then_some(n as u8)).collect();
        let result=(||{
            let i=self.interface;
            for ep in [i.command,i.status,i.input,i.output]{t.clear_halt(ep.address)?;}
            let tag=self.recovery_tag();let stream=self.stream(tag);let mut bytes=[0;268];
            for &lun in &luns {
                self.recovery_token=Some(t.submit_out(i.command.address,0,&task(tag,lun,Task::LogicalUnitReset)?)?);
                let receipt=self.recovery_wait(t,&mut[])?;
                if receipt.stalled || receipt.bytes!=16{return Err(Error::Completion);}
                let mut acknowledged=false;
                for _ in 0..32 {
                    self.recovery_token=Some(t.submit_in(i.status.address,stream,bytes.len())?);
                    let n=self.recovery_status(t,&mut bytes)?;let receipt=Receipt::parse(&bytes[..n])?;
                    if receipt.tag==tag {
                        if receipt.status!=(Status::Response{additional:[0;3],code:0}){return Err(Error::Completion);}
                        acknowledged=true;break;
                    }
                    // An old command's queued status can precede the reset
                    // response on HS. No other tags are accepted on SS.
                    if stream!=0 || !self.old_status(receipt){return Err(Error::Completion);}
                }
                if !acknowledged{return Err(Error::Completion);}
            }
            if stream!=0 {
                for index in 0..self.used_tags.len() {
                    if !self.used_tags[index]{continue;}let old_tag=index as u16+1;
                    let mut empty=false;
                    for _ in 0..32 {
                        self.recovery_token=Some(t.submit_in(i.status.address,old_tag,bytes.len())?);
                        match self.recovery_status(t,&mut bytes) {
                            Err(Error::Timeout) if self.recovery_token.is_none()=>{empty=true;break;},
                            Ok(n)=>{let receipt=Receipt::for_tag(&bytes[..n],old_tag)?;if !matches!(receipt.status,Status::Sense{..}){return Err(Error::Completion);}},
                            Err(e)=>return Err(e),
                        }
                    }
                    if !empty{return Err(Error::Completion);}
                }
            }
            Ok(())
        })();
        if let Err(e)=result{self.recovery_broken=true;return Err(e);}
        self.luns.fill(false);self.used_tags.fill(false);self.failed=false;Ok(luns)
    }
    fn old_status(&self,r:Receipt<'_>)->bool{
        let Some(index)=r.tag.checked_sub(1) else{return false;};
        self.used_tags.get(usize::from(index))==Some(&true) && matches!(r.status,Status::ReadReady|Status::WriteReady|Status::Sense{..})
    }
    fn recovery_status<T:Transport<Token=K>>(&mut self,t:&mut T,bytes:&mut[u8])->Result<usize>{
        let result=self.recovery_wait(t,bytes)?;
        if result.stalled || result.bytes>bytes.len(){return Err(Error::Completion);}Ok(result.bytes)
    }
    fn recovery_wait<T:Transport<Token=K>>(&mut self,t:&mut T,bytes:&mut[u8])->Result<TransferResult>{
        let token=self.recovery_token.ok_or(Error::Bounds)?;
        for _ in 0..2_000_000 {
            match t.poll(token,bytes) {
                Ok(Some(r))=>{self.recovery_token=None;return Ok(r);},
                Ok(None)=>core::hint::spin_loop(),
                Err(Error::Timeout)=>{
                    // Timeout is a drain barrier only after successful DMA
                    // retirement, never after an unfenced observation limit.
                    match t.cancel(token){Ok(())|Err(Error::Bounds)=>self.recovery_token=None,Err(e)=>return Err(e)}
                    return Err(Error::Timeout);
                },
                Err(e)=>return Err(e),
            }
        }
        // Keep ownership for cancel_all. A polling limit is not proof that a
        // status stream is empty and therefore must not establish tag reuse.
        Err(Error::Controller)
    }
}
