//! Local web-response ownership, without a transport or foreign callback.
//! The app/web boundary supplies owned metadata/body values. The owner adapter
//! borrows a delivery only through its callback, then acknowledges it natively.
use alloc::{collections::VecDeque,vec::Vec};
use crate::connection::ConnectionGeneration;
use aluminos_http::Header;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error {Capacity,Exhausted,State}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TerminalFailure{Capacity,Storage}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Key {generation:ConnectionGeneration,id:u64}
impl Key {pub fn generation(self)->ConnectionGeneration{self.generation}
    /// Local request serial within its generation; not a global browser ID.
    pub fn serial(self)->u64{self.id}
}
#[derive(Debug)]
pub enum Body {Finite(Vec<u8>),Stream(Vec<u8>)}
#[derive(Debug)]
pub struct Reply {pub status:u16,pub headers:Vec<Header>,pub body:Body}
#[derive(Debug)]
pub enum Output {Headers{status:u16,fields:Vec<Header>},Body(Vec<u8>),Finish}
#[derive(Debug)]
pub struct Delivery {key:Key,token:u64,output:Output,failure:Option<TerminalFailure>}
impl Delivery {
    pub fn key(&self)->Key{self.key}
    pub fn token(&self)->u64{self.token}
    pub fn output(&self)->&Output{&self.output}
    pub fn failure(&self)->Option<TerminalFailure>{self.failure}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Decision {Deliver,Skip,CancelledFinish}
struct Request {
    key:Key,reserved:bool,cancelled:bool,stream:bool,finishing:bool,
    paused:bool,chunked:bool,body_offset:usize,
    headers:Option<(u16,Vec<Header>)>,initial:Option<Vec<u8>>,pending:VecDeque<Vec<u8>>,
    returned:Option<Output>,in_flight:Option<u64>,
    failure:Option<TerminalFailure>,
}
pub struct Ledger {requests:Vec<Request>,limits:Option<(usize,usize)>,next:u64,next_token:u64,cursor:usize}
impl Ledger {
    pub fn memory_backed()->Self{Self{requests:Vec::new(),limits:None,next:1,next_token:1,cursor:0}}
    pub fn bounded(requests:usize,chunks:usize)->Result<Self,Error>{
        if requests==0||chunks==0{return Err(Error::Capacity);}
        Ok(Self{limits:Some((requests,chunks)),..Self::memory_backed()})
    }
    /// Reserve the request and its terminal lifetime BEFORE a mutating native
    /// operation. Uncommitted reservations publish no callback and can abort.
    pub fn reserve(&mut self,generation:ConnectionGeneration)->Result<Key,Error>{
        if generation.0==0{return Err(Error::State);}
        if self.limits.is_some_and(|(limit,_)|self.requests.len()>=limit){return Err(Error::Capacity);}
        let next=self.next.checked_add(1).ok_or(Error::Exhausted)?;
        self.requests.try_reserve(1).map_err(|_|Error::Capacity)?;
        let key=Key{generation,id:self.next};self.next=next;
        self.requests.push(Request{key,paused:false,chunked:false,body_offset:0,reserved:true,cancelled:false,stream:false,finishing:false,headers:None,initial:None,pending:VecDeque::new(),returned:None,in_flight:None,failure:None});
        Ok(key)
    }
    pub fn abort(&mut self,key:Key)->bool{
        let Some(index)=self.requests.iter().position(|r|r.key==key&&r.reserved&&r.in_flight.is_none())else{return false;};
        self.requests.remove(index);true
    }
    /// Failure returns the exact unconsumed reply; no response is published.
    pub fn commit(&mut self,key:Key,reply:Reply)->Result<(),Reply>{
        let Some(request)=self.requests.iter_mut().find(|r|r.key==key&&r.reserved&&!r.cancelled)else{return Err(reply);};
        if !(100..=599).contains(&reply.status){return Err(reply);}
        request.headers=Some((reply.status,reply.headers));
        let initial=match reply.body{Body::Finite(bytes)=>{request.stream=false;bytes},Body::Stream(bytes)=>{request.stream=true;bytes}};
        request.initial=(!initial.is_empty()).then_some(initial);request.reserved=false;Ok(())
    }
    /// Event stream backpressure returns owned bytes. Native callers may cancel
    /// and reconnect/resync; silently losing an invalidation is not permitted.
    pub fn push(&mut self,key:Key,bytes:Vec<u8>)->Result<(),Vec<u8>>{
        let Some(request)=self.requests.iter_mut().find(|r|r.key==key&&!r.reserved&&!r.cancelled&&!r.finishing&&r.failure.is_none()&&r.stream)else{return Err(bytes);};
        if self.limits.is_some_and(|(_,limit)|request.pending.len()>=limit)||request.pending.try_reserve(1).is_err(){return Err(bytes);}
        request.pending.push_back(bytes);Ok(())
    }
    pub fn cancel(&mut self,key:Key)->bool{
        let Some(request)=self.requests.iter_mut().find(|r|r.key==key)else{return false;};request.cancelled=true;true
    }
    pub fn pause_response(&mut self, key: Key, paused: bool) -> bool {
        let Some(request) = self.requests.iter_mut().find(|r| r.key == key) else { return false; };
        request.chunked = true;
        request.paused = paused;
        true
    }
    pub fn wants_chunk(&self,key:Key)->bool{
        self.requests.iter().any(|request|request.key==key&&!request.paused&&!request.reserved&&!request.cancelled&&!request.finishing&&request.failure.is_none()&&request.stream&&request.headers.is_none()&&request.initial.is_none()&&request.pending.is_empty()&&request.returned.is_none()&&request.in_flight.is_none())
    }
    pub fn finish(&mut self,key:Key)->Result<(),Error>{
        let request=self.requests.iter_mut().find(|request|request.key==key&&!request.reserved&&!request.cancelled&&!request.finishing&&request.stream&&request.failure.is_none()).ok_or(Error::State)?;
        request.stream=false;Ok(())
    }
    pub fn fail(&mut self,key:Key,error:TerminalFailure)->bool{
        let Some(request)=self.requests.iter_mut().find(|request|request.key==key&&!request.reserved&&!request.cancelled&&!request.finishing)else{return false;};
        if request.failure.is_none(){request.failure=Some(error);}true
    }
    pub fn cancel_generation(&mut self,generation:ConnectionGeneration){for request in &mut self.requests{if request.key.generation==generation{request.cancelled=true;}}}
    pub fn retired(&self,generation:ConnectionGeneration)->bool{!self.requests.iter().any(|r|r.key.generation==generation)}
    pub fn active(&self)->usize{self.requests.len()}
    /// At most one event from a request can be queued/in a callback. Token and
    /// generation remain live through callback return AND owned-capture drop.
    pub fn take(&mut self)->Result<Option<Delivery>,Error>{
        let length=self.requests.len();
        for offset in 0..length{
            let index=(self.cursor+offset)%length;let request=&mut self.requests[index];
            if request.reserved||request.in_flight.is_some(){continue;}
            if request.paused && !request.cancelled && request.failure.is_none() { continue; }
            if !request.cancelled&&request.failure.is_none()&&request.returned.is_none()&&request.headers.is_none()&&request.initial.is_none()&&request.pending.is_empty()&&request.stream{continue;}
            let next=self.next_token.checked_add(1).ok_or(Error::Exhausted)?;
            let output=if let Some(output)=request.returned.take(){output}else if request.cancelled||request.failure.is_some(){
                request.headers=None;request.initial=None;request.pending.clear();request.finishing=true;Output::Finish
            }else if let Some((status,fields))=request.headers.take(){Output::Headers{status,fields}}
            else if let Some(mut bytes) = request.initial.take().or_else(|| request.pending.pop_front()) {
                const STREAM_BATCH: usize = 64 * 1024;
                let offset = request.body_offset;
                if request.chunked && bytes.len() - offset > STREAM_BATCH {
                    let mut batch = Vec::new();
                    if batch.try_reserve_exact(STREAM_BATCH).is_err() {
                        request.failure = Some(TerminalFailure::Capacity);
                        request.finishing = true;
                        Output::Finish
                    } else {
                        let end = offset + STREAM_BATCH;
                        batch.extend_from_slice(&bytes[offset..end]);
                        request.initial = Some(bytes);
                        request.body_offset = end;
                        Output::Body(batch)
                    }
                } else {
                    // Preserve the allocation identity for the final event acknowledgement.
                    if offset != 0 {
                        bytes.copy_within(offset.., 0);
                        bytes.truncate(bytes.len() - offset);
                        request.body_offset = 0;
                    }
                    Output::Body(bytes)
                }
            }
            else{request.finishing=true;Output::Finish};
            let token=self.next_token;self.next_token=next;request.in_flight=Some(token);self.cursor=(index+1)%length;
            let failure=matches!(output,Output::Finish).then_some(request.failure).flatten();
            return Ok(Some(Delivery{key:request.key,token,output,failure}));
        }Ok(None)
    }
    /// Revalidate immediately before foreign dispatch, outside all native
    /// borrows. Cancellation after a body callback starts retains its payload;
    /// it suppresses only future callbacks and changes the terminal result.
    pub fn decision(&self,delivery:&Delivery)->Decision{
        let Some(request)=self.requests.iter().find(|r|r.key==delivery.key&&r.in_flight==Some(delivery.token))else{return Decision::Skip;};
        if request.cancelled{if matches!(delivery.output,Output::Finish){Decision::CancelledFinish}else{Decision::Skip}}else if request.failure.is_some()&&!matches!(delivery.output,Output::Finish){Decision::Skip}else{Decision::Deliver}
    }
    /// Native-only acknowledgement after the callback and all nested pumps have
    /// returned. A JS closed flag, request finish observer or empty queue is not
    /// sufficient to retire a generation while a delivery still owns its bytes.
    pub fn complete(&mut self,delivery:Delivery)->Result<(),Delivery>{
        let Some(index)=self.requests.iter().position(|r|r.key==delivery.key&&r.in_flight==Some(delivery.token))else{return Err(delivery);};
        if matches!(delivery.output,Output::Finish){self.requests.remove(index);}else{self.requests[index].in_flight=None;}
        Ok(())
    }
    /// Executor admission failure retains every event byte and ordering. A later
    /// retry receives a fresh token, so a stale acknowledgement cannot retire it.
    pub fn return_delivery(&mut self,delivery:Delivery)->Result<(),Delivery>{
        let Some(request)=self.requests.iter_mut().find(|r|r.key==delivery.key&&r.in_flight==Some(delivery.token)&&r.returned.is_none())else{return Err(delivery);};
        request.in_flight=None;request.returned=Some(delivery.output);Ok(())
    }
}
