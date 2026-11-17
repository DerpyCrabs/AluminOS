//! Explicit runtime workload for disposable fixture disks. No write is admitted
//! until every byte of that disk matches the diagnostic fixture.
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion,Error};
use crate::storage_service::Client;
pub const MAGIC:&[u8]=b"ALUMINOS USB DISPOSABLE STORAGE TEST v1\n";
pub fn initial(sector:u64,index:usize)->u8 {
    if sector==0 && index<MAGIC.len(){MAGIC[index]}else{((sector*29+index as u64*7+13)%251) as u8}
}
pub fn written(lun:u8,cycle:u8,index:usize)->u8 {((usize::from(lun)*31+usize::from(cycle)*17+index*7)%251) as u8}
/// Read-only preflight used by an independently scheduled native consumer.
/// Each advance consumes at most one receipt; the caller owns event waiting.
pub struct InitialRead {sector:u64,done:bool}
impl InitialRead {
    pub fn start(disk:&mut impl BlockDevice)->Result<Self,Error> {
        if disk.geometry().sectors!=128 || disk.max_transfer_sectors()<8 {return Err(Error::Unsupported);}
        disk.try_read(0,8)?;Ok(Self{sector:0,done:false})
    }
    pub fn advance(&mut self,disk:&mut impl BlockDevice)->Result<bool,Error> {
        if self.done {return Ok(true);}
        let Some(receipt)=disk.poll()? else{return Ok(false);};
        match receipt {
            Completion::Read{sector,data} if sector==self.sector && data.len()==4096=>{
                if data.iter().enumerate().any(|(i,b)|*b!=initial(sector+(i/512) as u64,i%512)){return Err(Error::Device);}
            },
            _=>return Err(Error::Device),
        }
        self.sector+=8;
        if self.sector==128 {self.done=true;}else{disk.try_read(self.sector,8)?;}
        Ok(self.done)
    }
}
#[derive(Clone,Copy)]enum Phase {Initial(u64),Saved(u64),Write(u8),Flush(u8),Read(u8),Watch,WriteWatch,Done}
struct Item {lun:u8,client:Client,phase:Phase}
pub struct Run {items:Vec<Item>,result:Option<Result<usize,Error>>}
impl Run {
    /// First invocation probes readiness under injected latency; after Timeout,
    /// a second explicit invocation verifies every saved byte without writing.
    pub fn timeout_probe(&mut self)->Result<bool,Error> {
        let verify=self.result==Some(Err(Error::Timeout));
        if !verify && !matches!(self.result,Some(Ok(_))){return Err(Error::Busy);}
        if verify {
            for item in &mut self.items {item.client.try_read(0,8)?;item.phase=Phase::Saved(0);}
        }else {
            let item=self.items.first_mut().ok_or(Error::Unsupported)?;
            item.client.try_read(7,8)?;item.phase=Phase::Watch;
        }
        self.result=None;Ok(verify)
    }
    pub fn retired(&mut self)->Result<(),Error> {
        if self.result!=Some(Err(Error::Device)){return Err(Error::Busy);}
        if self.items.iter_mut().any(|i|i.client.try_read(0,1)!=Err(Error::Device)){return Err(Error::Device);}Ok(())
    }
    /// Read-only verification of the prior flushed image through new clients.
    pub fn saved(clients:Vec<(crate::controller::DeviceId,u8,Client)>)->Result<Self,Error> {
        let mut run=Self::start(clients)?;for item in &mut run.items {item.phase=Phase::Saved(0);}Ok(run)
    }

    /// Write only the already verified disposable fixture, without replay after failure.
    pub fn write_watch(&mut self)->Result<(),Error> {
        if !matches!(self.result,Some(Ok(_))){return Err(Error::Busy);}
        let item=self.items.first_mut().ok_or(Error::Unsupported)?;
        let bytes:Vec<_>=(0..4096).map(|i|written(item.lun,9,i)).collect();
        item.client.try_write(32,&bytes)?;item.phase=Phase::WriteWatch;
        self.result=None;Ok(())
    }
    pub fn watch(&mut self)->Result<(),Error> {
        if !matches!(self.result,Some(Ok(_))){return Err(Error::Busy);}
        for item in &mut self.items {item.client.try_read(7,8)?;item.phase=Phase::Watch;}
        self.result=None;Ok(())
    }
    pub fn start(clients:Vec<(crate::controller::DeviceId,u8,Client)>)->Result<Self,Error> {
        if clients.is_empty() {return Err(Error::Unsupported);}
        if clients.iter().any(|(_,_,c)|c.geometry().sectors!=128 || c.geometry().read_only || !c.supports_flush()) {return Err(Error::Unsupported);}
        let mut items=Vec::new();
        for (_,lun,mut client) in clients {client.try_read(0,8)?;items.push(Item{lun,client,phase:Phase::Initial(0)});}
        Ok(Self{items,result:None})
    }
    pub fn advance(&mut self)->Option<Result<usize,Error>> {
        if self.result.is_some(){return None;}
        for item in &mut self.items {
            if matches!(item.phase,Phase::Done){continue;}
            let result=(|| {
                let Some(completion)=item.client.poll()? else{return Ok(());};
                item.phase=match (item.phase,completion) {
                    (Phase::Initial(sector),Completion::Read{sector:actual,data}) if actual==sector && data.len()==4096=>{
                        if data.iter().enumerate().any(|(i,b)|*b!=initial(sector+(i/512) as u64,i%512)){return Err(Error::Device);}
                        if sector+8<128 {item.client.try_read(sector+8,8)?;Phase::Initial(sector+8)}else{submit_write(item,0)?;Phase::Write(0)}
                    },
                    (Phase::Saved(sector),Completion::Read{sector:actual,data}) if actual==sector && data.len()==4096=>{
                        if data.iter().enumerate().any(|(i,b)| {
                            let at=sector*512+i as u64;
                            let expected=if (7*512..15*512).contains(&at){written(item.lun,7,(at-7*512) as usize)}else{initial(at/512,(at%512) as usize)};
                            *b!=expected
                        }){return Err(Error::Device);}
                        if sector+8<128 {item.client.try_read(sector+8,8)?;Phase::Saved(sector+8)}else{Phase::Done}
                    },
                    (Phase::Write(cycle),Completion::Write{sector:7,sectors:8})=>{item.client.try_flush()?;Phase::Flush(cycle)},
                    (Phase::Flush(cycle),Completion::Flush)=>{item.client.try_read(7,8)?;Phase::Read(cycle)},
                    (Phase::Read(cycle),Completion::Read{sector:7,data}) if data.len()==4096=>{
                        if data.iter().enumerate().any(|(i,b)|*b!=written(item.lun,cycle,i)){return Err(Error::Device);}
                        if cycle==7 {Phase::Done}else{submit_write(item,cycle+1)?;Phase::Write(cycle+1)}
                    },
                    (Phase::WriteWatch,Completion::Write{sector:32,sectors:8})=>{
                        let bytes:Vec<_>=(0..4096).map(|i|written(item.lun,9,i)).collect();
                        item.client.try_write(32,&bytes)?;Phase::WriteWatch
                    },
                    (Phase::Watch,Completion::Read{sector:7,data}) if data.len()==4096=>{
                        if data.iter().enumerate().any(|(i,b)|*b!=written(item.lun,7,i)){return Err(Error::Device);}
                        item.client.try_read(7,8)?;Phase::Watch
                    },
                    _=>return Err(Error::Device),
                };Ok(())
            })();
            if let Err(e)=result {self.result=Some(Err(e));return self.result;}
        }
        if self.items.iter().all(|i|matches!(i.phase,Phase::Done)){self.result=Some(Ok(self.items.len()));}
        self.result
    }
}
fn submit_write(item:&mut Item,cycle:u8)->Result<(),Error> {
    let bytes:Vec<_>=(0..4096).map(|i|written(item.lun,cycle,i)).collect();item.client.try_write(7,&bytes)
}
