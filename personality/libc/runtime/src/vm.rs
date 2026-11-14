//! Finite whole-allocation VM. All flags, descriptors and range checks stay here.
extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
use crate::{activation::Runtime, boundary::{code,valid}, native::*};
use crate::range_index::RangeIndex;
use core::{ffi::c_void, mem::ManuallyDrop};
// The personality bounds representable foreign memory, not architecture table
// capacity. Actual mapping admission belongs to NativeServices; protect/unmap
// additionally require the exact retained owner and its quiescent range.
pub const MAX_PAGES: usize = isize::MAX as usize / 4096;
fn rounded(size:usize)->Result<usize>{
    if size==0 {return Err(Error::Invalid);}
    let n=size.checked_add(4095).ok_or(Error::Overflow)? & !4095;
    if n/4096>MAX_PAGES{return Err(Error::Exhausted);} Ok(n)
}
fn access(prot:i32)->Result<MappingAccess>{match prot{1=>Ok(MappingAccess::ReadOnly),3=>Ok(MappingAccess::ReadWrite),0|2|4..=7=>Err(Error::Unsupported),_=>Err(Error::Invalid)}}
struct Entry<P>{owner:ManuallyDrop<P>,pins:usize,immutable:bool,healthy:bool}
/// Dropping the table deliberately retains live foreign mappings.
pub(crate) struct Mappings<P:MappingLease,const N:usize>{slots:Box<[Option<Entry<P>>]>,index:RangeIndex<N>,pending:usize}
impl<P:MappingLease,const N:usize> Mappings<P,N>{
    #[cfg(test)]
    pub fn new()->Self{Self::try_new().expect("mapping metadata allocation")}
    pub fn try_new()->Result<Self>{
        let mut slots=Vec::new();
        slots.try_reserve_exact(N).map_err(|_|Error::Exhausted)?;
        slots.resize_with(N,||None);
        Ok(Self{slots:slots.into_boxed_slice(),index:RangeIndex::try_new()?,pending:0})
    }
    pub(crate) fn reserve(&mut self)->Result<()> {
        if self.index.len()+self.pending>=N{return Err(Error::Exhausted);}
        self.pending+=1;Ok(())
    }
    pub(crate) fn cancel_reservation(&mut self){self.pending=self.pending.checked_sub(1).expect("mapping reservation");}
    #[cfg(test)]
    fn vacant(&self)->Result<usize>{self.index.vacant()}
    fn exact(&self,address:usize,bytes:usize)->Result<usize>{
        if address==0 || address%4096!=0{return Err(Error::Invalid);}
        let i=self.index.exact(address).ok_or(Error::Invalid)?;
        let e=self.slots[i].as_ref().ok_or(Error::Io)?;
        if e.owner.bytes()!=bytes{return Err(Error::Invalid);}
        if !e.healthy{return Err(Error::Io);} if e.pins!=0{return Err(Error::Busy);} Ok(i)
    }
    pub fn pin(&mut self,address:usize,bytes:usize)->Result<Option<usize>>{
        let end=address.checked_add(bytes).ok_or(Error::Invalid)?;
        if let Some(i)=self.index.overlap(address,end){
            let e=self.slots[i].as_mut().ok_or(Error::Io)?;
            let base=e.owner.base().as_ptr() as usize;let limit=base.checked_add(e.owner.bytes()).ok_or(Error::Overflow)?;
            if !e.healthy{return Err(Error::Io);}
            if address<base || end>limit{return Err(Error::Invalid);}
            e.pins=e.pins.checked_add(1).ok_or(Error::Overflow)?;return Ok(Some(i));
        }Ok(None)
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
            let reservation=self.reserve_memory(crate::activation::MemoryKind::Mapping)?;
            let owner=if anonymous{self.backend.map_zeroed(bytes/4096,mode)?}else{
                let file=self.state(|state| state.fds.pin(fd))?;
                let result=self.backend.map_file(&file,offset as u64,size,mode,if immutable{FileView::Immutable}else{FileView::Private});
                { let _mask=self.backend.mask(); drop(file); }
                result?
            };
            // Do not drop a malformed native owner: foreign/native aliases
            // may exist even on contract violation. Quarantine then fatal.
            let owner=ManuallyDrop::new(owner);
            if owner.bytes()!=bytes || owner.base().as_ptr() as usize%4096!=0 || owner.access()!=mode{self.backend.fatal();}
            let pointer=owner.base().as_ptr().cast();
            reservation.publish(|s|{
                let slot=s.mappings.index.insert(pointer as usize,bytes).unwrap_or_else(|_|self.backend.fatal());
                s.mappings.slots[slot]=Some(Entry{owner,pins:0,immutable,healthy:true});
            });
            unsafe{out.write(pointer);}Ok(())
        })())
    }
    /// # Safety
    /// Every foreign access has quiesced, including pointers retained by tasks.
    pub unsafe fn vm_protect(&self,pointer:*mut c_void,size:usize,prot:i32)->i32{
        self.check();code((||{let bytes=rounded(size)?;let mode=access(prot)?;self.memory(|s|{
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
        self.check();code((||{let bytes=rounded(size)?;self.memory(|s|{
            let i=s.mappings.exact(pointer as usize,bytes)?;
            let e=s.mappings.slots[i].take().ok_or(Error::Io)?;
            s.mappings.index.remove(i);
            self.backend.release_mapping(ManuallyDrop::into_inner(e.owner))
        })})())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::ptr::NonNull;
    use std::alloc::{alloc_zeroed,dealloc,Layout};
    struct View { base:NonNull<u8> }
    // Test-only backing comes from distinct live aligned host allocations.
    // View has no Drop; the test reclaims storage only after dropping the table.
    unsafe impl MappingLease for View {
        fn base(&self)->NonNull<u8>{self.base}
        fn bytes(&self)->usize{4096}
        fn access(&self)->MappingAccess{MappingAccess::ReadWrite}
    }
    #[test]
    fn indexed_mapping_pins_exactness_and_poisoning() {
        let layout=Layout::from_size_align(4096,4096).unwrap();
        let pointers=core::array::from_fn::<_,4,_>(|_|NonNull::new(unsafe{alloc_zeroed(layout)}).unwrap());
        let mut table=Mappings::<View,4>::new();
        for p in pointers {
            let slot=table.vacant().unwrap();assert_eq!(table.index.insert(p.as_ptr() as usize,4096),Ok(slot));
            table.slots[slot]=Some(Entry{owner:ManuallyDrop::new(View{base:p}),pins:0,immutable:false,healthy:true});
        }
        assert_eq!(table.vacant(),Err(Error::Exhausted));
        let base=pointers[2].as_ptr() as usize;
        let pin=table.pin(base+16,32).unwrap().unwrap();
        assert_eq!(table.exact(base,4096),Err(Error::Busy));
        assert_eq!(table.pin(base+4095,2),Err(Error::Invalid));
        table.unpin(pin).unwrap();
        assert_eq!(table.exact(base,4096),Ok(pin));
        assert_eq!(table.exact(base,4095),Err(Error::Invalid));
        table.slots[pin].as_mut().unwrap().healthy=false;
        assert_eq!(table.exact(base,4096),Err(Error::Io));
        assert_eq!(table.pin(base+16,32),Err(Error::Io));
        assert_eq!(table.pin(usize::MAX,2),Err(Error::Invalid));
        drop(table);
        for p in pointers {unsafe{dealloc(p.as_ptr(),layout)};}
    }
}
