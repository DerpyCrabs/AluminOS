//! Resolve lazy inodes and SEEK_END before descriptor serialization.
//! Only the identity recheck and nonblocking lock operation run under the mask.
use crate::{abi,activation::Runtime,boundary::valid,native::*};
impl<B:NativeServices,const F:usize,const M:usize,const T:usize> Runtime<B,F,M,T>{
    pub(crate) unsafe fn file_lock(&self,fd:i32,command:i32,arg:usize)->Result<()> {
        let pointer=arg as *mut abi::Flock;valid(pointer,1)?;
        // SAFETY: fcntl's caller supplies a readable/writable struct flock.
        let mut request=unsafe{pointer.read()};
        let kind=match request.kind{0=>Some(FileLockKind::Read),1=>Some(FileLockKind::Write),2 if command==6=>None,_=>return Err(Error::Invalid)};
        if !(0..=2).contains(&request.whence){return Err(Error::Invalid)}
        let pin=self.state(|s|s.fds.pin(fd))?;
        let size = self.backend.prepare_file_lock(&pin).and_then(|()| {
            if request.whence == 2 { self.backend.metadata(&pin).map(|m| m.length) } else { Ok(0) }
        });
        let result=size.and_then(|size|self.state(|s|{
            let file=s.fds.file(fd)?;
            if !core::ptr::eq(file,pin.as_ref()){return Err(Error::BadHandle)}
            let base=match request.whence{0=>0,1=>s.fds.cursor(fd)?,2=>size,_=>unreachable!()};
            let (start,length)=abi::lock_range(base,request.start,request.length)?;
            if command==6{self.backend.set_file_lock(file,start,length,kind)}else{
                if let Some(lock)=self.backend.query_file_lock(file,start,length,kind.ok_or(Error::Invalid)?)?{
                    request.kind=match lock.kind{FileLockKind::Read=>0,FileLockKind::Write=>1};
                    request.whence=0;request.start=i64::try_from(lock.start).map_err(|_|Error::Overflow)?;
                    request.length=i64::try_from(lock.length).map_err(|_|Error::Overflow)?;request.pid=lock.owner.get() as i32;
                }else{request.kind=2;}
                Ok(())
            }
        }));
        {let _mask=self.backend.mask();drop(pin);}
        result?;
        if command==5{
            // SAFETY: same live caller-owned output validated above.
            unsafe{pointer.write(request)};
        }
        Ok(())
    }
}
