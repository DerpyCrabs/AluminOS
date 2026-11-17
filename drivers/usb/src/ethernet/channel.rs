//! Exclusive NetworkDevice client and USB owner exchange CPU-owned frames only.
//! Locks never span controller access, consumer callbacks or notifications.
use alloc::{collections::VecDeque,sync::Arc};
use aluminos_net::{Error,Frame,FrameRef,FrameSink,MacAddress,NetworkDevice};
pub const RX_CAPACITY:usize=8;
pub trait Notify:Send+Sync {fn request(&self);fn completion(&self);}
enum Tx {Idle,Queued(Frame),Active,Complete}
struct State {tx:Tx,rx:VecDeque<Frame>,closed:bool}
struct Shared {state:spin::Mutex<State>,notify:Arc<dyn Notify>}
pub struct Owner {shared:Arc<Shared>}
pub struct Client {shared:Arc<Shared>,mac:MacAddress}
pub fn pair(mac:MacAddress,notify:Arc<dyn Notify>)->(Owner,Client){
    let shared=Arc::new(Shared{state:spin::Mutex::new(State{tx:Tx::Idle,rx:VecDeque::new(),closed:false}),notify});
    (Owner{shared:shared.clone()},Client{shared,mac})
}
impl Shared {
    fn close(&self){let changed={let mut s=self.state.lock();let changed=!s.closed;s.closed=true;s.tx=Tx::Idle;s.rx.clear();changed};
        if changed{self.notify.request();self.notify.completion();}}
}
impl Owner {
    /// Moves the queued frame once. The active transfer continues to apply
    /// backpressure until its completion is reclaimed by the client.
    pub fn take_transmit(&mut self)->Option<Frame>{
        let mut s=self.shared.state.lock();if s.closed || !matches!(s.tx,Tx::Queued(_)){return None;}
        let Tx::Queued(frame)=core::mem::replace(&mut s.tx,Tx::Active) else{unreachable!()};Some(frame)
    }
    pub fn transmitted(&mut self)->Result<(),Error>{
        {let mut s=self.shared.state.lock();if s.closed{return Err(Error::Device);}if !matches!(s.tx,Tx::Active){return Err(Error::Protocol);}s.tx=Tx::Complete;}
        self.shared.notify.completion();Ok(())
    }
    pub fn closed(&self)->bool{self.shared.state.lock().closed}
    pub fn has_request(&self)->bool{let s=self.shared.state.lock();s.closed || matches!(s.tx,Tx::Queued(_))}
    pub fn close(&mut self){self.shared.close();}
}
impl FrameSink for Owner {
    fn can_receive(&self)->bool{let s=self.shared.state.lock();!s.closed && s.rx.len()<RX_CAPACITY}
    fn receive(&mut self,frame:FrameRef<'_>){
        {let mut s=self.shared.state.lock();if s.closed{return;}assert!(s.rx.len()<RX_CAPACITY);s.rx.push_back(Frame::copy_from(frame));}
        self.shared.notify.completion();
    }
}
impl Drop for Owner {fn drop(&mut self){self.shared.close();}}
impl Drop for Client {fn drop(&mut self){self.shared.close();}}
impl Client {
    /// Runtime registers/arms its completion event before this readiness check.
    /// The owner uses the paired request event for TX and newly freed RX space.
    pub fn prepare_wait(&self)->Result<bool,Error>{let s=self.shared.state.lock();if s.closed{return Err(Error::Device);}Ok(matches!(s.tx,Tx::Complete) || !s.rx.is_empty())}
}
impl NetworkDevice for Client {
    fn mac_address(&self)->MacAddress{self.mac}
    fn transmit(&mut self,frame:FrameRef<'_>)->Result<(),Error>{
        {let mut s=self.shared.state.lock();if s.closed{return Err(Error::Device);}if !matches!(s.tx,Tx::Idle){return Err(Error::Busy);}s.tx=Tx::Queued(Frame::copy_from(frame));}
        self.shared.notify.request();Ok(())
    }
    fn poll(&mut self,budget:usize,sink:&mut dyn FrameSink)->Result<usize,Error>{
        if budget==0{return Ok(0);}let mut count=0;
        {let mut s=self.shared.state.lock();if s.closed{return Err(Error::Device);}if matches!(s.tx,Tx::Complete){s.tx=Tx::Idle;count=1;}}
        // Reclaim TX even when the consumer cannot accept RX. All callbacks run
        // outside the lock; only this exclusive client removes received frames.
        while count<budget.min(RX_CAPACITY+1) && sink.can_receive(){
            let frame={let mut s=self.shared.state.lock();if s.closed{return Err(Error::Device);}s.rx.pop_front()};
            let Some(frame)=frame else{break;};
            self.shared.notify.request();sink.receive(frame.as_ref());count+=1;
        }
        Ok(count)
    }
}
