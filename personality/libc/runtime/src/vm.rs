//! Finite whole-allocation VM. All flags, descriptors and range checks stay here.
use crate::{activation::Runtime, boundary::{code,valid}, native::*};
use core::{ffi::c_void, mem::ManuallyDrop};
pub const MAX_PAGES: usize = 7168;
fn rounded(size:usize)->Result<usize>{
    if size==0 {return Err(Error::Invalid);}
    let n=size.checked_add(4095).ok_or(Error::Overflow)? & !4095;
    if n/4096>MAX_PAGES{return Err(Error::Exhausted);} Ok(n)
}
fn access(prot:i32)->Result<MappingAccess>{match prot{1=>Ok(MappingAccess::ReadOnly),3=>Ok(MappingAccess::ReadWrite),0|2|4..=7=>Err(Error::Unsupported),_=>Err(Error::Invalid)}}
struct Entry<P>{owner:ManuallyDrop<P>,pins:usize,immutable:bool,healthy:bool}
/// Dropping the table deliberately retains live foreign mappings.
pub(crate) struct Mappings<P:MappingLease,const N:usize>{slots:[Option<Entry<P>>;N]}
impl<P:MappingLease,const N:usize> Mappings<P,N>{
    pub fn new()->Self{Self{slots:core::array::from_fn(|_|None)}}
    fn vacant(&self)->Result<usize>{self.slots.iter().position(Option::is_none).ok_or(Error::Exhausted)}
    fn exact(&self,address:usize,bytes:usize)->Result<usize>{
        if address==0 || address%4096!=0{return Err(Error::Invalid);}
        let i=self.slots.iter().position(|s|s.as_ref().is_some_and(|e|e.owner.base().as_ptr() as usize==address && e.owner.bytes()==bytes)).ok_or(Error::Invalid)?;
        let e=self.slots[i].as_ref().ok_or(Error::Io)?;
        if !e.healthy{return Err(Error::Io);} if e.pins!=0{return Err(Error::Busy);} Ok(i)
    }
    pub fn pin(&mut self,address:usize,bytes:usize)->Result<Option<usize>>{
        let end=address.checked_add(bytes).ok_or(Error::Invalid)?;
        for (i,e) in self.slots.iter_mut().enumerate(){if let Some(e)=e{
            let base=e.owner.base().as_ptr() as usize;let limit=base.checked_add(e.owner.bytes()).ok_or(Error::Overflow)?;
            if address<limit && end>base{
                if !e.healthy{return Err(Error::Io);}
                if address<base || end>limit{return Err(Error::Invalid);}
                e.pins=e.pins.checked_add(1).ok_or(Error::Overflow)?;return Ok(Some(i));
            }
        }}Ok(None)
    }
    pub fn unpin(&mut self,i:usize)->Result<()>{let e=self.slots.get_mut(i).and_then(Option::as_mut).ok_or(Error::Invalid)?;e.pins=e.pins.checked_sub(1).ok_or(Error::Invalid)?;Ok(())}
}
impl<B:NativeServices,const F:usize,const M:usize,const T:usize> Runtime<B,F,M,T>{
    /// # Safety
    /// Outputs are live and writable. Returned views obey foreign quiescence:
    /// all users, including suspended tasks, stop before protect/unmap.
    pub unsafe fn vm_map(&self,_hint:*mut c_void,size:usize,prot:i32,flags:i32,fd:i32,offset:i64,out:*mut *mut c_void)->i32{
        self.check();code((||{
            valid(out,1)?;let bytes=rounded(size)?;let mode=access(prot)?;
            // Ordinary hint is advisory. Fixed placement and all extra flags
            // are rejected; ignoring a fixed request would fabricate success.
            if flags & !(1|2|0x20)!=0{return Err(Error::Unsupported);}
            let sharing=flags&3;if sharing!=1 && sharing!=2{return Err(Error::Invalid);}
            if offset<0 || offset%4096!=0{return Err(Error::Invalid);}
            let anonymous=flags&0x20!=0;
            if anonymous && (sharing!=2 || offset!=0){return Err(Error::Unsupported);}
            let immutable=!anonymous && sharing==1;
            if immutable && mode!=MappingAccess::ReadOnly{return Err(Error::Unsupported);}
            self.state(|s|{
                let slot=s.mappings.vacant()?;
                let owner=if anonymous{self.backend.map_zeroed(bytes/4096,mode)?}else{
                    let file=s.fds.file(fd)?;
                    self.backend.map_file(file,offset as u64,size,mode,if immutable{FileView::Immutable}else{FileView::Private})?
                };
                // Do not drop a malformed native owner: foreign/native aliases
                // may exist even on contract violation. Quarantine then fatal.
                let owner=ManuallyDrop::new(owner);
                if owner.bytes()!=bytes || owner.base().as_ptr() as usize%4096!=0 || owner.access()!=mode{self.backend.fatal();}
                let pointer=owner.base().as_ptr().cast();
                s.mappings.slots[slot]=Some(Entry{owner,pins:0,immutable,healthy:true});
                unsafe{out.write(pointer);}Ok(())
            })
        })())
    }
    /// # Safety
    /// Every foreign access has quiesced, including pointers retained by tasks.
    pub unsafe fn vm_protect(&self,pointer:*mut c_void,size:usize,prot:i32)->i32{
        self.check();code((||{let bytes=rounded(size)?;let mode=access(prot)?;self.state(|s|{
            let i=s.mappings.exact(pointer as usize,bytes)?;
            let e=s.mappings.slots[i].as_mut().ok_or(Error::Io)?;
            if e.immutable && mode!=MappingAccess::ReadOnly{return Err(Error::Denied);}
            e.healthy=false;
            self.backend.protect_mapping(&mut e.owner,mode)?;
            if e.owner.access()!=mode{self.backend.fatal();}e.healthy=true;Ok(())
        })})())
    }
    /// # Safety
    /// No foreign pointer into this view remains live after successful release.
    pub unsafe fn vm_unmap(&self,pointer:*mut c_void,size:usize)->i32{
        self.check();code((||{let bytes=rounded(size)?;self.state(|s|{
            let i=s.mappings.exact(pointer as usize,bytes)?;
            let e=s.mappings.slots[i].take().ok_or(Error::Io)?;
            self.backend.release_mapping(ManuallyDrop::into_inner(e.owner))
        })})())
    }
}
