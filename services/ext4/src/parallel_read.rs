//! Cooperative read lanes. Only Batch owns/polls the real device; ports own
//! requests and completions, never references into another lane or caller.
use super::*;
use aluminos_block::{Geometry,ReadBuffer,Error as Io};

struct Port {geometry:Geometry,max:u32,request:Option<(u64,u32)>,completion:Option<Completion>}
impl BlockDevice for Port {
    fn geometry(&self)->Geometry{self.geometry}
    fn queue_depth(&self)->usize{1}
    fn max_transfer_sectors(&self)->u32{self.max}
    fn supports_flush(&self)->bool{false}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),Io>{
        if self.request.is_some(){return Err(Io::Busy)}
        if count==0||count>self.max||sector.checked_add(u64::from(count)).is_none_or(|end|end>self.geometry.sectors){return Err(Io::Bounds)}
        self.request=Some((sector,count));Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),Io>{Err(Io::ReadOnly)}
    fn try_flush(&mut self)->Result<(),Io>{Err(Io::Unsupported)}
    fn poll(&mut self)->Result<Option<Completion>,Io>{
        let done=self.completion.take();if done.is_some(){self.request=None;}Ok(done)
    }
}
struct Lane {token:u64,index:usize,handle:ReadHandle<Port>,submitted:bool}
pub(super) struct Batch<D:BlockDevice>{pub device:D,pub ranges:ReservedRanges,lanes:Vec<Lane>,failed:Option<Error>,cursor:usize}
impl<D:BlockDevice> Batch<D>{
    pub fn new(device:D,ranges:ReservedRanges)->Self{Self{device,ranges,lanes:Vec::new(),failed:None,cursor:0}}
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        crate::ProgressState::from_read_wait(self.prepare_read_wait())
    }
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if let Some(e)=self.failed{return Err(e)}
        if self.lanes.is_empty() || self.lanes.iter().any(|l| !l.submitted
            || l.handle.reader.pending.is_none()
            || l.handle.reader.device.completion.is_some()) {return Ok(true)}
        self.device.prepare_wait().map_err(Error::Io)
    }
    pub fn empty(&self)->bool{self.lanes.is_empty()}
    pub fn prepare(&mut self)->Result<ReservedRanges,Error>{
        if self.failed.is_some(){return Err(Error::State)}
        if self.lanes.len()==crate::MAX_PARALLEL_READS{return Err(Error::Io(Io::Busy))}
        self.lanes.try_reserve(1).map_err(|_|Error::Io(Io::Resources))?;
        self.ranges.try_copy()
    }
    pub fn insert(&mut self,token:u64,index:usize,file:Parked,ranges:ReservedRanges,offset:u64,length:usize)->Result<(),Error>{
        let port=Port{geometry:self.device.geometry(),max:self.device.max_transfer_sectors(),request:None,completion:None};
        let mut handle=resume(port,ranges,file);
        handle.read_at(offset,length)?;
        self.lanes.push(Lane{token,index,handle,submitted:false});Ok(())
    }
    pub fn poll(&mut self)->Result<Option<(u64,usize,Parked,ReadBuffer)>,Error>{
        if let Some(e)=self.failed{return Err(e)}
        let result=self.advance();if let Err(e)=result{self.failed=Some(e)}result
    }
    fn advance(&mut self)->Result<Option<(u64,usize,Parked,ReadBuffer)>,Error>{
        // Advance each independent extent walker once. A completed lane returns
        // its inode/cache owner before its caller is allowed to close it.
        let count=self.lanes.len();
        for step in 0..count {
            let index=(self.cursor+step)%count;
            if let Some(done)=self.finish_lane(index)? {return Ok(Some(done))}
        }
        // Overlapping physical reads wait locally: sector identity alone is
        // sufficient to route completions only while ranges are disjoint.
        let mut in_flight=self.lanes.iter().filter(|l|l.submitted).count();
        for step in 0..count {
            let index=(self.cursor+step)%count;
            if in_flight>=self.device.read_queue_depth(){break}
            let lane=&self.lanes[index];if lane.submitted||lane.handle.reader.device.completion.is_some(){continue}
            let Some((sector,sectors))=lane.handle.reader.device.request else{continue};
            if self.lanes.iter().any(|other|other.submitted&&other.handle.reader.device.request.is_some_and(|(s,n)|s<sector+u64::from(sectors)&&sector<s+u64::from(n))){continue}
            match self.device.try_read(sector,sectors){
                Ok(())=>{self.lanes[index].submitted=true;in_flight+=1},
                Err(Io::Busy)=>continue,
                Err(e)=>return Err(Error::Io(e)),
            }
        }
        if count!=0{self.cursor=(self.cursor+1)%count;}
        if in_flight!=0{
            if let Some(done)=self.device.poll().map_err(Error::Io)?{
                let Completion::Read{sector,ref data}=done else{return Err(Error::Corrupt)};
                let index=self.lanes.iter().position(|l|l.submitted&&l.handle.reader.device.request.is_some_and(|(s,_)|s==sector)).ok_or(Error::Corrupt)?;
                let lane=&mut self.lanes[index];
                if data.len()!=lane.handle.reader.device.request.unwrap().1 as usize*512{return Err(Error::Corrupt)}
                lane.submitted=false;lane.handle.reader.device.completion=Some(done);
                // Consume the completion already in hand. This does not poll
                // the real device again or spin on pending I/O; a finished
                // response can reach its caller in this same owner turn.
                return self.finish_lane(index);
            }
        }
        Ok(None)
    }
    fn finish_lane(&mut self,index:usize)->Result<Option<(u64,usize,Parked,ReadBuffer)>,Error>{
        let Some(bytes)=self.lanes[index].handle.poll_read()? else{return Ok(None)};
        let lane=self.lanes.remove(index);let (_,_,file)=park(lane.handle)?;
        self.cursor=if self.lanes.is_empty(){0}else{index%self.lanes.len()};
        Ok(Some((lane.token,lane.index,file,bytes)))
    }

}
