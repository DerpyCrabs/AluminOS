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

pub struct Queue {tail:u32,head:u32,sequence:u32,poisoned:bool,log_pending:bool}
impl Queue {
    /// Only after successful initial CTB registration with zeroed descriptors.
    pub fn registered()->Self{Self{tail:0,head:0,sequence:0,poisoned:false,log_pending:false}}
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
        let sequence=self.sequence.wrapping_add(1);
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
            // stage detects capacity before writing any device-visible words.
            Err(Error::Wire(wire::Error::Full))=>{self.poisoned=false;Ok(false)}
            result=>result.map(|()|true),
        }
    }

    fn fast_request<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],send:&mut[u32])->Result<(),Error<I::Error>>{
        self.publish(io,action,payload,true,send)?;
        self.poisoned=false;
        Ok(())
    }
    fn publish<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],fast:bool,
        send:&mut[u32])->Result<u16,Error<I::Error>>{
        if self.poisoned{return Err(Error::Poisoned);}
        if send.len()!=layout::H2G_BYTES/4{return Err(Error::Wire(wire::Error::Geometry));}
        // The CT header carries the low 16 bits. Synchronous replies are
        // consumed before another request can publish; ambiguous I/O poisons the queue.
        let sequence=self.sequence.wrapping_add(1);
        let fence=sequence as u16;
        let mut packet=[0;wire::MAX_MESSAGE_WORDS];
        let count=wire::request(&mut packet,fence,action,0,payload,fast).map_err(Error::Wire)?;
        self.poisoned=true;
        let desc=descriptor(io,layout::H2G_DESCRIPTOR)?;
        let tail=wire::stage(send,desc,self.tail,&packet[..count]).map_err(Error::Wire)?;
        for index in 0..count {
            let slot=(self.tail as usize+index)%send.len();
            io.write(layout::H2G_RING+slot*4,send[slot]).map_err(Error::Io)?;
        }
        io.publish();
        io.write(layout::H2G_DESCRIPTOR+4,tail).map_err(Error::Io)?;
        self.tail=tail;self.sequence=sequence;
        io.publish();io.notify().map_err(Error::Io)?;
        Ok(fence)
    }
    fn exchange<I:Io>(&mut self,io:&mut I,action:u16,payload:&[u32],event:Option<(u32,u32,usize)>,
        send:&mut[u32],recv:&mut[u32],out:&mut[u32])->Result<wire::Reply,Error<I::Error>>{
        if self.poisoned{return Err(Error::Poisoned);}
        if send.len()!=layout::H2G_BYTES/4 || recv.len()!=layout::G2H_BYTES/4 {
            return Err(Error::Wire(wire::Error::Geometry));
        }
        let fence=self.publish(io,action,payload,event.is_some(),send)?;
        let start=io.now_ns();let mut previous=start;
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
