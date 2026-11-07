//! Bounded vectored file I/O. One pinned cursor operation covers the gathered
//! prefix, including append; larger requests return a legal partial count.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::c_void;
use crate::{activation::Runtime,boundary::{code,valid},native::*};
#[repr(C)]
#[derive(Clone,Copy)]
pub struct IoVec {pub base:*mut c_void,pub length:usize}
impl<B:NativeServices,const F:usize,const M:usize,const T:usize> Runtime<B,F,M,T>{
    /// Native caller owns accessible descriptor/buffer memory for the call.
    pub unsafe fn vectored(&self,fd:i32,vectors:*const IoVec,count:i32,out:*mut isize,write:bool)->i32{
        self.check();
        code((||{
            valid(out,1)?;
            if !(0..=1024).contains(&count){return Err(Error::Invalid)}
            if count!=0{valid(vectors,count as usize)?;}
            let vectors={let _mask=self.backend.mask();
                if count==0{Vec::new()}else{unsafe{core::slice::from_raw_parts(vectors,count as usize)}.to_vec()}};
            let mut bytes=Vec::new();
            let result=(||{
                let mut total=0usize;
                for vector in &vectors{
                    if vector.length!=0{valid(vector.base.cast::<u8>(),vector.length)?;}
                    total=total.checked_add(vector.length).filter(|&n|n<=isize::MAX as usize).ok_or(Error::Invalid)?;
                }
                {let _mask=self.backend.mask();bytes.resize(total.min(65536),0);}
                if write{
                    let mut position=0;
                    for vector in &vectors{
                        let n=vector.length.min(bytes.len()-position);
                        if n!=0{unsafe{core::ptr::copy(vector.base.cast::<u8>(),bytes.as_mut_ptr().add(position),n)};}
                        position+=n;if position==bytes.len(){break}
                    }
                }
                let n=self.file_io(fd,|file|if write{file.write(self.backend,&bytes)}else{file.read(self.backend,&mut bytes)})?;
                if !write{
                    let mut position=0;
                    for vector in &vectors{
                        let length=vector.length.min(n-position);
                        if length!=0{unsafe{core::ptr::copy(bytes.as_ptr().add(position),vector.base.cast::<u8>(),length)};}
                        position+=length;if position==n{break}
                    }
                }
                Ok(n)
            })();
            {let _mask=self.backend.mask();drop(bytes);drop(vectors);}
            let n=result?;unsafe{out.write(n as isize)};Ok(())
        })())
    }
}
