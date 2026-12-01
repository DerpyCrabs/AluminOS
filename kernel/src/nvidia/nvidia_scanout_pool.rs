//! Pure ownership ledger for the display's two retained primary extents.
//! Imports grant addressability; only a checkout grants permission to write.
#![forbid(unsafe_code)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Error {Invalid,Busy}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Import {pub id:u64,pub address:u64,pub bytes:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Lease {pub token:u64,pub slot:usize,pub pending:bool}
pub(super) struct Pool {
    pub token:u64,pub output:usize,pub imports:[Option<Import>;2],pub lease:Option<Lease>,
}
impl Pool {
    pub fn new(token:u64,output:usize)->Result<Self,Error> {
        if token==0 {return Err(Error::Invalid);}
        Ok(Self {token,output,imports:[None;2],lease:None})
    }
    pub fn install(&mut self,slot:usize,import:Import)->Result<(),Error> {
        if self.lease.is_some() {return Err(Error::Busy);}
        if slot>=self.imports.len() || self.imports[slot].is_some() || import.id==0 || import.address==0 || import.bytes==0
            || self.imports.iter().flatten().any(|i|i.id==import.id) {return Err(Error::Invalid);}
        self.imports[slot]=Some(import);Ok(())
    }
    pub fn acquire(&mut self,current:usize,token:u64)->Result<Option<usize>,Error> {
        if current>=self.imports.len() || token==0 {return Err(Error::Invalid);}
        if self.lease.is_some() {return Ok(None);}
        // Both real slots must already have stable imports before the hot path.
        if self.imports.iter().any(Option::is_none) {return Err(Error::Invalid);}
        let slot=(0..self.imports.len()).find(|&s|s!=current).ok_or(Error::Invalid)?;
        self.lease=Some(Lease {token,slot,pending:false});Ok(Some(slot))
    }
    pub fn begin(&mut self,token:u64)->Result<usize,Error> {
        let lease=self.lease.as_mut().filter(|l|l.token==token && !l.pending).ok_or(Error::Invalid)?;
        lease.pending=true;Ok(lease.slot)
    }
    pub fn cancel(&mut self,token:u64)->Result<(),Error> {
        if !self.lease.is_some_and(|l|l.token==token && !l.pending) {return Err(Error::Invalid);}
        self.lease=None;Ok(())
    }
    pub fn retire(&mut self,token:u64)->Result<(),Error> {
        if !self.lease.is_some_and(|l|l.token==token && l.pending) {return Err(Error::Invalid);}
        self.lease=None;Ok(())
    }
    pub fn can_forget(&self,slot:usize,id:u64)->Result<(),Error> {
        if self.lease.is_some() {return Err(Error::Busy);}
        if !self.imports.get(slot).is_some_and(|i|i.is_some_and(|i|i.id==id)) {return Err(Error::Invalid);}
        Ok(())
    }
    pub fn can_close(&self)->Result<(),Error> {
        if self.lease.is_some() || self.imports.iter().any(Option::is_some) {return Err(Error::Busy);}
        Ok(())
    }
}
