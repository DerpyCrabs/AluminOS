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
struct Lane {token:u64,index:usize,handle:ReadHandle<Port>,submitted:bool,cancelled:bool,ahead:Option<(u64,usize)>}
pub(super) struct Batch<D:BlockDevice>{pub device:D,pub ranges:ReservedRanges,lanes:Vec<Lane>,failed:Option<Error>,cursor:usize}
impl<D:BlockDevice> Batch<D>{
    pub fn new(device:D,ranges:ReservedRanges)->Self{Self{device,ranges,lanes:Vec::new(),failed:None,cursor:0}}
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        crate::ProgressState::from_read_wait(self.prepare_read_wait())
    }
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if let Some(e)=self.failed{return Err(e)}
        if self.lanes.is_empty() || self.lanes.iter().any(|l| !l.cancelled
            && (l.handle.reader.pending.is_none()
                || l.handle.reader.device.request.is_none()
                || l.handle.reader.device.completion.is_some())) {return Ok(true)}
        let in_flight=self.lanes.iter().filter(|l|l.submitted).count();
        let unsent_demand=self.unsent_demand();
        if in_flight<self.device.read_queue_depth()
            && (0..self.lanes.len()).any(|index|self.can_submit(index,unsent_demand)){return Ok(true)}
        // An unsent lane can be waiting on another lane's overlapping read or
        // on transport capacity. Neither is software work until IO completes.
        self.device.prepare_wait().map_err(Error::Io)
    }
    fn unsent_demand(&self)->bool{
        self.lanes.iter().any(|l|l.token!=0&&!l.submitted&&l.handle.reader.device.request.is_some())
    }
    fn can_submit(&self,index:usize,unsent_demand:bool)->bool{
        let lane=&self.lanes[index];
        if lane.submitted||lane.cancelled||lane.handle.reader.device.completion.is_some()||(lane.token==0&&unsent_demand){return false}
        if lane.token==0&&self.lanes.iter().any(|other|other.token==0&&other.submitted){return false}
        let Some((sector,sectors))=lane.handle.reader.device.request else{return false};
        !self.lanes.iter().any(|other|other.submitted&&other.handle.reader.device.request.is_some_and(|(s,n)|s<sector+u64::from(sectors)&&sector<s+u64::from(n)))
    }
    pub fn only_background_reads(&self)->bool{!self.lanes.is_empty()&&self.lanes.iter().all(|l|l.token==0)}
    pub fn has_background_reads(&self)->bool{self.lanes.iter().any(|l|l.token==0)}
    pub fn cancel_background_reads(&mut self){
        self.lanes.retain_mut(|lane|{
            if lane.token!=0{return true}
            if lane.submitted{lane.cancelled=true;true}else{false}
        });
        self.cursor=0;
    }
    pub fn empty(&self)->bool{self.lanes.is_empty()}
    pub fn prepare(&mut self)->Result<ReservedRanges,Error>{
        if self.failed.is_some(){return Err(Error::State)}
        if self.lanes.iter().filter(|l|l.token!=0).count()>=crate::MAX_PARALLEL_READS{return Err(Error::Io(Io::Busy))}
        self.lanes.try_reserve(1).map_err(|_|Error::Io(Io::Resources))?;
        self.ranges.try_copy()
    }
    pub fn insert(&mut self,token:u64,index:usize,mut file:Parked,ranges:ReservedRanges,offset:u64,length:usize,ahead:Option<(u64,usize)>)->Result<bool,Error>{
        if token==0{return Err(Error::State)}
        // Prepare an independently owned snapshot before moving the demand
        // handle. Speculation never borrows the caller or its descriptor.
        let inode=file.inode.number;
        let speculative=ahead.and_then(|(start,len)|{
            if len==0||len>crate::MAX_READ_BYTES{return None}
            Some((file.read_snapshot().ok()?,self.ranges.try_copy().ok()?,start,len))
        });
        let port=Port{geometry:self.device.geometry(),max:self.device.max_transfer_sectors(),request:None,completion:None};
        let mut handle=resume(port,ranges,file);
        handle.read_at(offset,length)?;
        self.lanes.push(Lane{token,index,handle,submitted:false,cancelled:false,ahead:None});
        let mut retained=false;
        if let Some((snapshot,ranges,start,len))=speculative {
            // Reuse retained coverage without creating another transport lane.
            if self.lanes.iter().any(|lane|lane.token==0&&!lane.cancelled
                &&lane.handle.inode_number()==inode&&lane.ahead.is_some_and(|(s,n)|
                    s<=start&&s.saturating_add(n as u64)>=start.saturating_add(len as u64))) {
                return Ok(true)
            }
            // One active speculative reader plus one waiting successor. A new
            // hint waits for capacity; retained triggers must never be displaced.
            let waiting=self.lanes.iter().position(|l|l.token==0&&!l.submitted);
            if waiting.is_none()&&self.lanes.try_reserve(1).is_ok(){
                let port=Port{geometry:self.device.geometry(),max:self.device.max_transfer_sectors(),request:None,completion:None};
                let mut handle=resume(port,ranges,snapshot);
                if handle.read_at(start,len).is_ok(){
                    let lane=Lane{token:0,index,handle,submitted:false,cancelled:false,ahead:Some((start,len))};
                    self.lanes.push(lane);retained=true;
                }
            }
        }
        Ok(retained)
    }
    pub fn poll(&mut self)->Result<Option<(u64,usize,Parked,ReadBuffer)>,Error>{
        if let Some(e)=self.failed{return Err(e)}
        let result=self.advance();if let Err(e)=result{self.failed=Some(e)}result
    }
    fn advance(&mut self)->Result<Option<(u64,usize,Parked,ReadBuffer)>,Error>{
        // Advance each independent extent walker once. A completed lane returns
        // its inode/cache owner before its caller is allowed to close it.
        // Removal can change both length and cursor; walk stable reverse indices.
        for background in [false,true] {
            for index in (0..self.lanes.len()).rev() {
                if (self.lanes[index].token==0)!=background {continue}
                if self.lanes[index].cancelled {continue}
                if let Some(done)=self.finish_lane(index)? {return Ok(Some(done))}
            }
        }
        // Overlapping physical reads wait locally: sector identity alone is
        // sufficient to route completions only while ranges are disjoint.
        let mut in_flight=self.lanes.iter().filter(|l|l.submitted).count();
        let count=self.lanes.len();
        let unsent_demand=self.unsent_demand();
        for step in 0..count {
            let index=(self.cursor+step)%count;
            if in_flight>=self.device.read_queue_depth(){break}
            if !self.can_submit(index,unsent_demand){continue}
            let (sector,sectors)=self.lanes[index].handle.reader.device.request.unwrap();
            let class = if self.lanes[index].token == 0 {
                aluminos_block::IoClass::Speculative
            } else {
                aluminos_block::IoClass::Demand
            };
            self.device.set_io_class(class);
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
                lane.submitted=false;
                if lane.cancelled {
                    self.lanes.remove(index);
                    self.cursor=0;
                    return Ok(None)
                }
                lane.handle.reader.device.completion=Some(done);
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
        // Detached speculation never publishes a descriptor index: ordinary
        // close may already have removed/swapped that table entry.
        if lane.token==0 {
            return Ok(None)
        }
        Ok(Some((lane.token,lane.index,file,bytes)))
    }

}
