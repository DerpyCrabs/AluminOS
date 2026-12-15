//! Serialized CTB requests. The owner supplies coherent volatile RAM accesses.
//! Errors poison the transport: no replay after uncertain publication.
#![forbid(unsafe_code)]
use super::{intel_guc_ct_setup as layout,intel_guc_transport as wire};

pub trait Io {
    type Error;
    fn read(&mut self,offset:usize)->Result<u32,Self::Error>;
    fn write(&mut self,offset:usize,value:u32)->Result<(),Self::Error>;
    fn publish(&mut self);
    fn notify(&mut self)->Result<(),Self::Error>;
    fn now_ns(&mut self)->u64;
    fn relax(&mut self);
}
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E>{Io(E),Wire(wire::Error),Poisoned,Clock,Timeout,Fence{expected:u16,observed:u16},Unexpected(wire::ReplyKind),Event{reply:wire::Reply,context:Option<u32>,detail:Option<u32>}}
#[repr(u32)]
pub enum TlbTarget { Engines = 0, GuC = 3 }

#[cfg(not(test))]
use crate::derpl_bridge as im;

#[cfg(not(test))]
static LANES:[core::sync::atomic::AtomicU64;2]=[const{core::sync::atomic::AtomicU64::new(0)};2];

#[cfg(not(test))]
pub(super) fn after_reset() {
    for (lane,owner) in LANES.iter().enumerate() {
        let epoch=owner.swap(0,core::sync::atomic::Ordering::AcqRel);
        if epoch!=0 && im::im_ct_stop(lane,epoch,true) {
            while im::im_ct_drain(lane,epoch).ok {}
        }
    }
}

#[cfg(not(test))]
fn descriptor_copy(d: wire::Descriptor) -> im::ImDescriptor {
    im::ImDescriptor { head:d.head, tail:d.tail, status:d.status }
}

pub struct Queue {
    #[cfg(test)]
    tail:u32,
    #[cfg(not(test))]
    lane:usize,
    #[cfg(not(test))]
    epoch:u64,
    head:u32,sequence:u32,poisoned:bool,log_pending:bool,
}
impl Queue {
    /// Only after successful initial CTB registration with zeroed descriptors.
    #[cfg(test)]
    pub fn registered()->Self{Self{tail:0,head:0,sequence:0,poisoned:false,log_pending:false}}

    #[cfg(not(test))]
    pub fn registered()->Self { Self::open(0) }

    #[cfg(not(test))]
    pub(super) fn open(lane:usize)->Self {
        use core::sync::atomic::{AtomicU64,Ordering};
        static EPOCH:AtomicU64=AtomicU64::new(1);
        let epoch=EPOCH.try_update(Ordering::Relaxed,Ordering::Relaxed,|e|e.checked_add(1)).unwrap_or(0);
        let rx=(layout::G2H_BYTES/4) as u32;
        // GuC 70 allows a packet to straddle the end of the ring.
        let admitted=im::im_ct_open(lane,epoch,(layout::H2G_BYTES/4) as u32,rx,rx-1,false);
        if admitted {LANES[lane].store(epoch,Ordering::Release);}
        Self{lane,epoch,head:0,sequence:0,poisoned:!admitted,log_pending:false}
    }

    pub(super) fn quarantine(&mut self) {
        self.poisoned=true;
        #[cfg(not(test))]
        im::im_ct_stop(self.lane,self.epoch,false);
    }
    /// GuC log backing is retained; no flush-complete is sent until copied.
    pub fn log_pending(&self)->bool{self.log_pending}
    pub fn request<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        self.exchange(io,action,payload,None,send,recv,out)
    }
    /// FAST enable is acknowledged by a context-tagged event, not a fenced
    /// response. This confirms scheduling only, never GPU execution.
    pub fn schedule<I:Io>(&mut self,io:&mut I,context:u32,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        self.exchange(io,0x1001,&[context,1],Some((context,0x1002,4)),send,recv,out)
    }
    pub fn disable<I:Io>(&mut self,io:&mut I,context:u32,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        self.exchange(io,0x1001,&[context,0],Some((context,0x1002,4)),send,recv,out)
    }
    /// The caller must first receive disable completion for this context.
    pub fn deregister<I:Io>(&mut self,io:&mut I,context:u32,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        self.exchange(io,0x4503,&[context],Some((context,0x4600,3)),send,recv,out)
    }
    /// Heavy invalidation with cache flush for engine translations or the GuC GGTT (GuC 70 ABI).
    /// There is at most one pending invalidation. Only the
    /// matching TLB_DONE event completes it; a CT response is not completion.
    /// The caller must publish PTE writes first and retain old/new backing
    /// through completion. This does not itself grant CPU table ownership.
    pub fn invalidate_tlb<I:Io>(&mut self,target:TlbTarget,io:&mut I,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<(u32,wire::Reply),Error<I::Error>>{
        let sequence=self.sequence.checked_add(1).ok_or(Error::Poisoned)?;
        let reply=self.exchange(io,0x7000,&[sequence,0x80000000 | target as u32],Some((sequence,0x7001,3)),send,recv,out)?;
        Ok((sequence,reply))
    }
    /// FAST kick of an already enabled context. Publication is not a GPU
    /// completion: the engine owner must independently wait on its receipt.
    pub fn submit<I:Io>(&mut self,io:&mut I,context:u32,send:&mut[u32])->Result<(),Error<I::Error>>{
        self.fast_request(io,0x1000,&[context],send)
    }

    /// Queue the SLPC minimum without waiting for a firmware reply. The caller
    /// supplies the boost or restored minimum in MHz, within fused limits.
    pub fn try_set_min_frequency<I:Io>(&mut self,io:&mut I,mhz:u32,send:&mut[u32])->Result<bool,Error<I::Error>>{
        const SET_PARAMETER:u32=(6<<8)|2;
        const MIN_GT_UNSLICE_MHZ:u32=6;
        match self.fast_request(io,0x3003,&[SET_PARAMETER,MIN_GT_UNSLICE_MHZ,mhz],send) {
            // Admission detects capacity before any device-visible write.
            Err(Error::Wire(wire::Error::Full))=>{self.poisoned=false;Ok(false)}
            result=>result.map(|()|true),
        }
    }

    fn fast_request<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],send:&mut[u32])->Result<(),Error<I::Error>>{
        let sent=self.publish(io,action,payload,true,0,send);
        if sent.is_err() && self.poisoned {self.quarantine();}
        sent.map(|_|self.poisoned=false)
    }
    fn publish<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],fast:bool,credit:u32,
        send:&mut[u32])->Result<(u16,u64),Error<I::Error>>{
        if self.poisoned{return Err(Error::Poisoned);}
        if send.len()!=layout::H2G_BYTES/4{return Err(Error::Wire(wire::Error::Geometry));}
        let mut packet=[0;wire::MAX_MESSAGE_WORDS];
        let count=wire::request(&mut packet,0,action,0,payload,fast).map_err(Error::Wire)?;
        self.poisoned=true;
        let desc=descriptor(io,layout::H2G_DESCRIPTOR)?;
        let now=io.now_ns();
        #[cfg(not(test))]
        let (sequence,tail)={
            let request=im::ImRequest{deadline:now.saturating_add(1_000_000_000),
                words:count as u32,credit,action};
            let plan=im::im_ct_send(self.lane,self.epoch,descriptor_copy(desc),request,now);
            if plan.fault{return Err(Error::Wire(wire::Error::Ownership));}
            if plan.sequence==0 {
                self.poisoned=false;
                return Err(Error::Wire(wire::Error::Full));
            }
            packet[0]|=u32::from(plan.fence)<<16;
            for offset in 0..plan.pad+plan.words {
                let word=im::im_ct_word(plan,offset,packet[offset.saturating_sub(plan.pad) as usize]);
                let slot=word.index as usize;
                *send.get_mut(slot).ok_or(Error::Wire(wire::Error::Geometry))?=word.value;
                io.write(layout::H2G_RING+slot*4,word.value).map_err(Error::Io)?;
            }
            (plan.sequence,plan.next)
        };
        // Architecture tests include this file without the kernel bridge.
        #[cfg(test)]
        let (sequence,tail)={
            let _=credit;
            let sequence=self.sequence.checked_add(1).ok_or(Error::Poisoned)?;
            packet[0]|=sequence<<16;
            let tail=wire::stage(send,desc,self.tail,&packet[..count]).map_err(Error::Wire)?;
            for index in 0..count {
                let slot=(self.tail as usize+index)%send.len();
                io.write(layout::H2G_RING+slot*4,send[slot]).map_err(Error::Io)?;
            }
            self.tail=tail;
            (sequence,tail)
        };
        io.publish();
        io.write(layout::H2G_DESCRIPTOR+4,tail).map_err(Error::Io)?;
        self.sequence=sequence;
        io.publish();io.notify().map_err(Error::Io)?;
        Ok((sequence as u16,now))
    }
    fn exchange<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],event:Option<(u32,u32,usize)>,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        let result=self.exchange_inner(io,action,payload,event,send,recv,out);
        // Includes wire-shape failures and uncertain I/O after reservation,
        // even when the owner retains the queue for postmortem diagnostics.
        if result.is_err() && self.poisoned {self.quarantine();}
        result
    }
    fn exchange_inner<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],event:Option<(u32,u32,usize)>,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        if self.poisoned{return Err(Error::Poisoned);}
        if send.len()!=layout::H2G_BYTES/4 || recv.len()!=layout::G2H_BYTES/4 {
            return Err(Error::Wire(wire::Error::Geometry));
        }
        let credit=event.map_or(wire::MAX_MESSAGE_WORDS,|(_,_,words)|words) as u32;
        let (fence,start)=self.publish(io,action,payload,event.is_some(),credit,send)?;
        let mut previous=start;
        let mut stalled_polls = 0;
        loop {
            let now = io.now_ns();
            if now < previous { return Err(Error::Clock); }
            if now == previous {
                stalled_polls += 1;
                if stalled_polls >= 1_000_000 { return Err(Error::Clock); }
            } else {
                stalled_polls = 0;
            }
            previous = now;
            if now-start>=1_000_000_000{return Err(Error::Timeout);}
            #[cfg(not(test))]
            if im::im_ct_poll(self.lane,self.epoch,now).mode!=1 {return Err(Error::Timeout);}
            let desc=descriptor(io,layout::G2H_DESCRIPTOR)?;
            if desc.head!=self.head{return Err(Error::Wire(wire::Error::Ownership));}
            if desc.status!=0{return Err(Error::Wire(wire::Error::Status));}
            if desc.head as usize>=recv.len() || desc.tail as usize>=recv.len(){
                return Err(Error::Wire(wire::Error::Geometry));
            }
            // Snapshot only published unread words. GuC cannot reuse them
            // until the CPU releases head, which happens after full decoding.
            let used=(desc.tail as usize+recv.len()-desc.head as usize)%recv.len();
            for index in 0..used.min(wire::MAX_MESSAGE_WORDS) {
                let slot=(self.head as usize+index)%recv.len();
                recv[slot]=io.read(layout::G2H_RING+slot*4).map_err(Error::Io)?;
            }
            if let Some(reply)=wire::receive(recv,desc,self.head,out).map_err(Error::Wire)? {
                // A firmware log notification can precede any response. Keep
                // its backing retained and defer copying/flush-complete to the
                // owner. It is never accepted as request or GPU completion.
                let log_event=reply.kind==wire::ReplyKind::Event && reply.data==0x8003 && reply.words==2;
                if log_event {
                    self.log_pending=true;
                } else if let Some((context,action,words))=event {
                    if reply.kind!=wire::ReplyKind::Event || reply.data!=action ||
                        reply.words!=words || out[2]!=context {return Err(Error::Event{reply,context:if reply.words>2{Some(out[2])}else{None},detail:if reply.words>3{Some(out[3])}else{None}});}
                } else {
                    if reply.fence!=fence{return Err(Error::Fence{expected:fence,observed:reply.fence});}
                    if !matches!(reply.kind,wire::ReplyKind::Success|wire::ReplyKind::Failure|wire::ReplyKind::Retry|wire::ReplyKind::Busy){
                        return Err(Error::Unexpected(reply.kind));
                    }
                }
                #[cfg(not(test))]
                {
                    // FAST events have no reply fence. Only the exact context,
                    // event action and size verified above authorize this tag.
                    let message=im::ImReply{
                        kind:if log_event {0} else if reply.kind==wire::ReplyKind::Busy {1} else {2},
                        words:reply.words as u32,
                        fence:if event.is_some(){fence}else{reply.fence},action,
                    };
                    let done=im::im_ct_receive(self.lane,self.epoch,descriptor_copy(desc),message,now);
                    if !done.ok || done.next!=reply.next_head ||
                        (!log_event && (done.sequence!=self.sequence || done.action!=action)) {
                        return Err(Error::Wire(wire::Error::Ownership));
                    }
                }
                io.publish();
                io.write(layout::G2H_DESCRIPTOR,reply.next_head).map_err(Error::Io)?;
                io.publish();self.head=reply.next_head;
                if log_event || reply.kind==wire::ReplyKind::Busy {continue;}
                // Return firmware failure/retry distinctly; never auto-replay.
                self.poisoned=false;return Ok(reply);
            }
            io.relax();
        }
    }
}
fn descriptor<I:Io>(io:&mut I,offset:usize)->Result<wire::Descriptor,Error<I::Error>>{
    Ok(wire::Descriptor{head:io.read(offset).map_err(Error::Io)?,
        tail:io.read(offset+4).map_err(Error::Io)?,status:io.read(offset+8).map_err(Error::Io)?})
}

#[cfg(not(test))]
impl Drop for Queue {
    fn drop(&mut self) {
        // Dropping a Rust handle alone never proves that the GuC stopped.
        self.quarantine();
    }
}
