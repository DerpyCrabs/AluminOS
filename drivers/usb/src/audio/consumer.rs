//! Blocking PCM control for a foreground consumer. Wait epochs are captured
//! before testing channel state; no access gate or channel lock spans parking.
use aluminos_audio::{Completion,Error,Format,Playback,QueuedPlayback};
use super::session::Client;
/// The native implementation masks local interrupts only inside access(), and
/// parks the foreground task in wait(). Neither method grants controller access.
pub trait Wait {
 fn now_ns(&self)->u64;
 fn epoch(&self)->u64;
 fn wait(&self,epoch:u64,deadline:u64);
 fn access<T>(&self,f:impl FnOnce()->T)->T;
}
pub struct Consumer<W:Wait>{client:Option<Client>,format:Format,wait:W}
impl<W:Wait> Consumer<W>{
 pub fn new(client:Client,wait:W)->Self{let format=client.format();Self{client:Some(client),format,wait}}
 fn fail(&mut self){let client=self.client.take();self.wait.access(||drop(client));}
 /// A timed-out consumer releases only CPU ownership. Its owner observes Drop
 /// and fences outstanding DMA; this path never frees or replays device buffers.
 fn control(&mut self,timeout_ns:u64,start:bool)->Result<(),Error>{
  let deadline=self.wait.now_ns().saturating_add(timeout_ns);
  loop{
   let epoch=self.wait.epoch();
   let result=self.wait.access(||{let client=self.client.as_mut().ok_or(Error::Device)?;if start{client.begin()}else{client.end()}});
   match result{Ok(())=>return Ok(()),Err(Error::Busy)=>{},Err(e)=>{self.fail();return Err(e);}}
   if self.wait.now_ns()>=deadline{self.fail();return Err(Error::Device);}
   self.wait.wait(epoch,deadline);
  }
 }
 pub fn begin(&mut self,timeout_ns:u64)->Result<(),Error>{self.control(timeout_ns,true)}
 pub fn end(&mut self,timeout_ns:u64)->Result<(),Error>{self.control(timeout_ns,false)}
 pub fn format(&self)->Format{self.format}
 pub fn set_queue_depth(&mut self,depth:usize)->Result<(),Error>{self.wait.access(||self.client.as_mut().ok_or(Error::Device)?.set_queue_depth(depth))}
 pub fn poll_timed_period(&mut self)->Result<Option<(Completion,u64)>,Error>{
  self.wait.access(||self.client.as_mut().ok_or(Error::Device)?.poll_timed_period())
 }
 pub fn timing(&self)->Result<super::session::Timing,Error>{self.wait.access(||Ok(self.client.as_ref().ok_or(Error::Device)?.timing()))}
 pub fn prepare_wait(&self)->Result<bool,Error>{self.wait.access(||self.client.as_ref().ok_or(Error::Device)?.prepare_wait())}
 pub fn wait_period(&mut self,timeout_ns:u64)->Result<Completion,Error>{
  let deadline=self.wait.now_ns().saturating_add(timeout_ns);
  loop{
   let epoch=self.wait.epoch();
   match self.poll_period(){Ok(Some(done))=>return Ok(done),Ok(None)=>{},Err(e)=>{self.fail();return Err(e);}}
   if self.wait.now_ns()>=deadline{self.fail();return Err(Error::Device);}
   self.wait.wait(epoch,deadline);
  }
 }
}
impl<W:Wait> QueuedPlayback for Consumer<W>{
 fn try_write_period(&mut self,samples:&[i16])->Result<(),Error>{self.wait.access(||self.client.as_mut().ok_or(Error::Device)?.try_write_period(samples))}
 fn poll_period(&mut self)->Result<Option<Completion>,Error>{self.wait.access(||self.client.as_mut().ok_or(Error::Device)?.poll_period())}
}
impl<W:Wait> Drop for Consumer<W>{fn drop(&mut self){self.fail();}}
