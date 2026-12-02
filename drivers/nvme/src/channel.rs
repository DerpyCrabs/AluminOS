//! Bounded namespace clients exchange owned CPU bytes, never PCI/DMA authority.
//! All notifications occur after releasing the channel lock. Runtime callers
//! apply their usual local IRQ masking policy to short channel operations.
use alloc::{sync::Arc,vec::Vec};
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
const SLOTS:usize=crate::controller::IO_SLOTS;
pub trait Notify:Send+Sync {fn request(&self);fn completion(&self);}
#[derive(Debug)]
pub enum Request {Read{sector:u64,sectors:u32},Write{sector:u64,data:Vec<u8>},Flush}
#[derive(Clone,Copy)]
enum Kind {Read,Write,Flush}
#[derive(Clone,Copy)]
struct Range {sector:u64,sectors:u32,kind:Kind}
enum Phase {Queued(Request),Running,Done(Completion)}
struct Slot {sequence:u64,range:Range,phase:Phase}
struct State {slots:[Option<Slot>;SLOTS],next:u64,failure:Option<Error>}
struct Shared {state:spin::Mutex<State>,notify:Arc<dyn Notify>}
pub struct Client {shared:Arc<Shared>,geometry:Geometry,max:u32,depth:usize}
pub struct Server {shared:Arc<Shared>}
/// An affine receipt capability, bound to the exact channel and generation.
pub struct Ticket {shared:Arc<Shared>,slot:usize,sequence:u64}
pub struct Work {pub ticket:Ticket,pub request:Request}
pub fn pair(geometry:Geometry,max_transfer_sectors:u32,depth:usize,notify:Arc<dyn Notify>)->Result<(Client,Server),Error> {
    if geometry.sectors==0 || max_transfer_sectors==0 || !(1..=SLOTS).contains(&depth) {return Err(Error::Bounds);}
    let shared=Arc::new(Shared{state:spin::Mutex::new(State{slots:core::array::from_fn(|_|None),next:1,failure:None}),notify});
    Ok((Client{shared:shared.clone(),geometry,max:max_transfer_sectors,depth},Server{shared}))
}
impl Shared {
    fn close(&self,error:Error) {
        {let mut s=self.state.lock();s.failure.get_or_insert(error);s.slots=core::array::from_fn(|_|None);}
        self.notify.request();self.notify.completion();
    }
}
impl Drop for Client {fn drop(&mut self){self.shared.close(Error::Device);}}
impl Drop for Server {fn drop(&mut self){self.shared.close(Error::Device);}}
impl Client {
    pub fn idle(&self)->bool {
        let s=self.shared.state.lock();s.failure.is_none() && s.slots.iter().all(Option::is_none)
    }
    fn range(&self,sector:u64,sectors:u32,kind:Kind)->Result<Range,Error> {
        if sectors==0 || sectors>self.max || sector.checked_add(u64::from(sectors)).is_none_or(|end|end>self.geometry.sectors) {
            return Err(Error::Bounds);
        }
        Ok(Range{sector,sectors,kind})
    }
    fn submit(&mut self,range:Range,request:Request)->Result<(),Error> {
        {
            let mut s=self.shared.state.lock();
            if let Some(e)=s.failure {return Err(e);}
            for slot in s.slots.iter().flatten() {
                if matches!(range.kind,Kind::Flush) || matches!(slot.range.kind,Kind::Flush)
                    || (range.sector<slot.range.sector+u64::from(slot.range.sectors)
                        && slot.range.sector<range.sector+u64::from(range.sectors)) {return Err(Error::Busy);}
            }
            let index=s.slots[..self.depth].iter().position(Option::is_none).ok_or(Error::Busy)?;
            let sequence=s.next;s.next=s.next.checked_add(1).ok_or(Error::Resources)?;
            s.slots[index]=Some(Slot{sequence,range,phase:Phase::Queued(request)});
        }
        self.shared.notify.request();Ok(())
    }
}
impl BlockDevice for Client {
    fn geometry(&self)->Geometry {self.geometry}
    fn queue_depth(&self)->usize {self.depth}
    fn max_transfer_sectors(&self)->u32 {self.max}
    fn supports_flush(&self)->bool {true}
    fn prepare_wait(&mut self)->Result<bool,Error> {
        let s=self.shared.state.lock();if let Some(e)=s.failure{return Err(e);}
        Ok(s.slots.iter().flatten().any(|slot|matches!(slot.phase,Phase::Done(_))))
    }
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error> {
        let range=self.range(sector,sectors,Kind::Read)?;self.submit(range,Request::Read{sector,sectors})
    }
    fn try_write(&mut self,sector:u64,data:&[u8])->Result<(),Error> {
        if self.geometry.read_only {return Err(Error::ReadOnly);}
        if data.len()%512!=0 {return Err(Error::Bounds);}
        let sectors=u32::try_from(data.len()/512).map_err(|_|Error::Bounds)?;
        let range=self.range(sector,sectors,Kind::Write)?;
        let mut bytes=Vec::new();bytes.try_reserve_exact(data.len()).map_err(|_|Error::Resources)?;bytes.extend_from_slice(data);
        self.submit(range,Request::Write{sector,data:bytes})
    }
    fn try_flush(&mut self)->Result<(),Error> {self.submit(Range{sector:0,sectors:0,kind:Kind::Flush},Request::Flush)}
    fn poll(&mut self)->Result<Option<Completion>,Error> {
        let mut s=self.shared.state.lock();if let Some(e)=s.failure{return Err(e);}
        let Some(index)=s.slots.iter().position(|p|p.as_ref().is_some_and(|v|matches!(v.phase,Phase::Done(_)))) else{return Ok(None)};
        let Phase::Done(c)=s.slots[index].take().unwrap().phase else{unreachable!()};Ok(Some(c))
    }
}
impl Server {
    pub fn is_closed(&self)->bool {self.shared.state.lock().failure.is_some()}
    pub fn ready(&self)->bool {
        let s=self.shared.state.lock();s.failure.is_some() || s.slots.iter().flatten().any(|p|matches!(p.phase,Phase::Queued(_)))
    }
    /// Removes only CPU-owned request data from the lock; execute it afterwards.
    pub fn take(&mut self)->Option<Work> {
        let mut s=self.shared.state.lock();if s.failure.is_some(){return None;}
        let index=s.slots.iter().enumerate().filter_map(|(i,p)|p.as_ref().filter(|v|matches!(v.phase,Phase::Queued(_))).map(|v|(i,v.sequence)))
            .min_by_key(|(_,sequence)|*sequence)?.0;
        let slot=s.slots[index].as_mut().unwrap();
        let Phase::Queued(request)=core::mem::replace(&mut slot.phase,Phase::Running) else{unreachable!()};
        Some(Work{request,ticket:Ticket{shared:self.shared.clone(),slot:index,sequence:slot.sequence}})
    }
    pub fn finish(&mut self,ticket:Ticket,result:Result<Completion,Error>)->Result<(),Error> {
        if !Arc::ptr_eq(&self.shared,&ticket.shared) {return Err(Error::Device);}
        {
            let mut s=self.shared.state.lock();if let Some(e)=s.failure{return Err(e);}
            let slot=s.slots[ticket.slot].as_mut().ok_or(Error::Device)?;
            if slot.sequence!=ticket.sequence || !matches!(slot.phase,Phase::Running) {return Err(Error::Device);}
            let valid=match &result {
                Ok(Completion::Read{sector,data})=>matches!(slot.range.kind,Kind::Read) && *sector==slot.range.sector && data.len()==slot.range.sectors as usize*512,
                Ok(Completion::Write{sector,sectors})=>matches!(slot.range.kind,Kind::Write) && *sector==slot.range.sector && *sectors==slot.range.sectors,
                Ok(Completion::Flush)=>matches!(slot.range.kind,Kind::Flush),Err(_)=>false,
            };
            if valid {slot.phase=Phase::Done(result.unwrap());}
            else {
                let error=result.err().unwrap_or(Error::Device);
                s.failure=Some(error);s.slots=core::array::from_fn(|_|None);
            }
        }
        self.shared.notify.completion();Ok(())
    }
    pub fn close(&mut self,error:Error) {self.shared.close(error);}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Reentrant {channel:spin::Mutex<Option<alloc::sync::Weak<Shared>>>}
    impl Notify for Reentrant {
        fn request(&self){self.completion();}
        fn completion(&self){
            let channel=self.channel.lock().as_ref().and_then(|c|c.upgrade());
            if let Some(c)=channel {assert!(c.state.try_lock().is_some(),"notification under channel lock");}
        }
    }
    #[test]
    fn callbacks_can_reenter_state_and_stale_generation_cannot_complete_reused_slot() {
        let notify=Arc::new(Reentrant::default());
        let (mut client,mut server)=pair(Geometry{sectors:1024,read_only:false},16,4,notify.clone()).unwrap();
        *notify.channel.lock()=Some(Arc::downgrade(&server.shared));
        client.try_flush().unwrap();let work=server.take().unwrap();
        let stale=Ticket{shared:work.ticket.shared.clone(),slot:work.ticket.slot,sequence:work.ticket.sequence};
        server.finish(work.ticket,Ok(Completion::Flush)).unwrap();client.poll().unwrap();
        client.try_flush().unwrap();let work=server.take().unwrap();
        assert_eq!(server.finish(stale,Ok(Completion::Flush)),Err(Error::Device));
        assert!(client.poll().unwrap().is_none());server.finish(work.ticket,Ok(Completion::Flush)).unwrap();
        client.poll().unwrap();
        server.shared.state.lock().next=u64::MAX;
        assert_eq!(client.try_flush(),Err(Error::Resources));assert!(!server.ready());
        server.close(Error::Device);
    }
}
