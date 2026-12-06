//! Exclusive bounded view of a partition, preserving asynchronous queue depth.
//! Construct only from an idle, exclusively owned transport. The partition
//! table parser supplies the checked extent; this layer enforces it for all I/O.
use alloc::vec::Vec;
use crate::{BlockDevice,Completion,Error,Geometry,SECTOR_BYTES};

#[derive(Clone,Copy,PartialEq,Eq)]
enum Pending {Read(u64,u32),Write(u64,u32),Flush}

pub struct Partition<D:BlockDevice> {
    device:D,start:u64,sectors:u64,pending:Vec<Pending>,depth:usize,failed:Option<Error>,
}
impl<D:BlockDevice> Partition<D> {
    pub fn new(device:D,start:u64,sectors:u64)->Result<Self,D> {
        let depth=device.queue_depth();
        if sectors==0 || start.checked_add(sectors).is_none_or(|end|end>device.geometry().sectors) || depth==0 {
            return Err(device)
        }
        let mut pending=Vec::new();
        if pending.try_reserve_exact(depth).is_err(){return Err(device)}
        Ok(Self{device,start,sectors,pending,depth,failed:None})
    }
    pub fn into_inner(self)->Result<D,Self> {
        if self.pending.is_empty() && self.failed.is_none(){Ok(self.device)}else{Err(self)}
    }
    fn range(&self,sector:u64,sectors:u32,is_write:bool)->Result<u64,Error> {
        if let Some(error)=self.failed{return Err(error)}
        if sectors==0 || sectors>self.max_transfer_sectors() || sector.checked_add(u64::from(sectors)).is_none_or(|end|end>self.sectors){return Err(Error::Bounds)}
        if self.pending.len()==self.depth {return Err(Error::Busy)}
        if is_write && self.pending.contains(&Pending::Flush) {return Err(Error::Busy)}
        let physical=self.start+sector;
        if self.pending.iter().any(|request| match *request {
            Pending::Read(start,count)|Pending::Write(start,count)=>physical<start+u64::from(count)&&start<physical+u64::from(sectors),
            Pending::Flush=>is_write,
        }){return Err(Error::Busy)}
        Ok(physical)
    }
    fn acquire(&mut self)->Result<Option<Completion>,Error> {
        let Some(completion)=self.device.poll()? else{return Ok(None)};
        let key=match &completion {
            Completion::Read{sector,data}=>{
                if data.is_empty()||data.len()%SECTOR_BYTES!=0{return Err(Error::Device)}
                Pending::Read(*sector,u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Device)?)
            },
            Completion::Write{sector,sectors}=>Pending::Write(*sector,*sectors),
            Completion::Flush=>Pending::Flush,
        };
        let index=self.pending.iter().position(|request|*request==key).ok_or(Error::Device)?;
        self.pending.swap_remove(index);
        Ok(Some(match completion {
            Completion::Read{sector,data}=>Completion::Read{sector:sector-self.start,data},
            Completion::Write{sector,sectors}=>Completion::Write{sector:sector-self.start,sectors},
            Completion::Flush=>Completion::Flush,
        }))
    }
}
impl<D:BlockDevice> BlockDevice for Partition<D> {
    fn prepare_wait(&mut self)->Result<bool,Error>{
        if let Some(e)=self.failed{return Err(e)}
        if self.pending.is_empty(){return Ok(true)}
        self.device.prepare_wait()
    }
    fn activate_interrupts(&mut self)->Result<(),Error>{
        if let Some(e)=self.failed{return Err(e)}
        if !self.pending.is_empty(){return Err(Error::Busy)}
        self.device.activate_interrupts()
    }
    fn set_io_class(&mut self,class:crate::IoClass){self.device.set_io_class(class)}
    fn begin_submit_batch(&mut self){self.device.begin_submit_batch()}
    fn commit_submissions(&mut self)->Result<(),Error>{
        if let Some(e)=self.failed{return Err(e)}
        if let Err(e)=self.device.commit_submissions(){self.failed=Some(e);return Err(e)}
        Ok(())
    }
    fn geometry(&self)->Geometry {Geometry{sectors:self.sectors,read_only:self.device.geometry().read_only}}
    fn queue_depth(&self)->usize {self.depth}
    fn max_transfer_sectors(&self)->u32 {self.device.max_transfer_sectors()}
    fn supports_flush(&self)->bool {self.device.supports_flush()}
    fn supports_fua(&self)->bool {self.device.supports_fua()}
    fn supports_direct_read(&self)->bool {self.device.supports_direct_read()}
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error> {
        let physical=self.range(sector,sectors,false)?;
        self.device.try_read(physical,sectors)?;
        self.pending.push(Pending::Read(physical,sectors));Ok(())
    }
    fn try_read_into(&mut self,sector:u64,dst:crate::DmaPageSpan)->Result<(),Error> {
        if let Some(error)=self.failed{return Err(error)}
        if !self.device.supports_direct_read(){return Err(Error::Unsupported)}
        let sectors=dst.sectors();
        let physical=self.range(sector,sectors,false)?;
        self.device.try_read_into(physical,dst)?;
        self.pending.push(Pending::Read(physical,sectors));Ok(())
    }
    fn try_write(&mut self,sector:u64,data:&[u8])->Result<(),Error> {
        if data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        let physical=self.range(sector,sectors,true)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        self.device.try_write(physical,data)?;
        self.pending.push(Pending::Write(physical,sectors));Ok(())
    }
    fn try_write_buffer(&mut self,sector:u64,data:crate::ReadBuffer)->Result<(),Error> {
        if data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        let physical=self.range(sector,sectors,true)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        self.device.try_write_buffer(physical,data)?;
        self.pending.push(Pending::Write(physical,sectors));Ok(())
    }
    fn try_write_fua(&mut self,sector:u64,data:&[u8])->Result<(),Error> {
        if data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        let physical=self.range(sector,sectors,true)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        self.device.try_write_fua(physical,data)?;
        self.pending.push(Pending::Write(physical,sectors));Ok(())
    }
    fn try_flush(&mut self)->Result<(),Error> {
        if let Some(error)=self.failed{return Err(error)}
        if self.pending.len()==self.depth
            || self.pending.iter().any(|p| matches!(p, Pending::Write(..) | Pending::Flush))
        {
            return Err(Error::Busy)
        }
        if !self.supports_flush(){return Err(Error::Unsupported)}
        self.device.try_flush()?;self.pending.push(Pending::Flush);Ok(())
    }
    fn poll(&mut self)->Result<Option<Completion>,Error> {
        if let Some(error)=self.failed{return Err(error)}
        let result=self.acquire();if let Err(error)=result{self.failed=Some(error)}result
    }
}
