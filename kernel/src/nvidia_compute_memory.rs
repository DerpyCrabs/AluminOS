//! Owned storage for the compiler-generated hardware diagnostic.
use super::{Error,RetainedBuffer,compute_image as image};
use aluminos_acpi::host::HostError;
use crate::nvidia_gpu_vm as vm;
pub(super) struct ComputeMemory {code:RetainedBuffer,qmd:RetainedBuffer,result:RetainedBuffer,push:RetainedBuffer,spare:Option<RetainedBuffer>,rebound:bool,push_va:u64,domain:&'static crate::dma::Domain<'static,'static>,frames:&'static crate::frame_owner::Frames}
const IMAGE:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/compute-image.bin"));
impl ComputeMemory {
    pub(super) fn prepare(domain:&'static crate::dma::Domain<'static,'static>,frames:&'static crate::frame_owner::Frames)->Result<Self,Error> {
        let shaders=image::parse(IMAGE).map_err(|_|HostError::Invalid)?;
        let allocate=|bytes:usize,fill:&dyn Fn(&mut [u8])|->Result<RetainedBuffer,Error> {
            let pages=frames.allocate((bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
            let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
            cpu.as_bytes_mut().fill(0);fill(cpu.as_bytes_mut());Ok(cpu.publish())
        };
        let code=allocate(image::COUNT*4096,&|out| {for (i,s) in shaders.iter().enumerate() {out[i*4096..i*4096+s.code.len()].copy_from_slice(s.code);}})?;
        let mut qmd_image=[0u8;4096];
        for (i,s) in shaders.iter().enumerate() {
            let qmd=&mut qmd_image[i*256..(i+1)*256];qmd.copy_from_slice(s.qmd);
            crate::nvidia_gr::qmd3_release(qmd,image::RESULT+8+i as u64*4,i as u32+1).map_err(|_|HostError::Invalid)?;
        }
        let qmd=allocate(4096,&|out|out.copy_from_slice(&qmd_image))?;
        let result=allocate(4096,&|out|out.fill(0xa5))?;
        let mut push_image=[0u8;4096];
        // An immediate NO_OPERATION and three immutable dispatch packets.
        push_image[..4].copy_from_slice(&0x80002040u32.to_le_bytes());
        for i in 0..image::COUNT {
            let words=crate::nvidia_gr::compute_dispatch(0xc7c0,image::QMD+i as u64*256,256)
                .map_err(|_|HostError::Invalid)?;
            // Like NVK command-buffer begin, invalidate the scheduler's QMD
            // cache before dispatch. QMDs may be reused after VA rebinding.
            for (j,word) in core::iter::once(&0x800020a6u32).chain(words[2..].iter()).enumerate() {
                let offset=16+i*16+j*4;push_image[offset..offset+4].copy_from_slice(&word.to_le_bytes());
            }
        }
        let push=allocate(4096,&|out|out.copy_from_slice(&push_image))?;
        Ok(Self {code,qmd,result,push,spare:None,rebound:false,push_va:0x500000,domain,frames})
    }
    pub(super) fn mappings(&self)->[vm::Mapping;4] {
        [(image::QMD,&self.qmd),(image::RESULT,&self.result),(image::CODE,&self.code),(0x500000,&self.push)]
            .map(|(va,buffer)|vm::Mapping {va,physical:buffer.address().get(),bytes:buffer.len() as u64,aperture:vm::Aperture::CoherentRam})
    }
    pub(super) fn pushes(&self,index:usize)->Result<alloc::vec::Vec<crate::nvidia_gr::Push>,Error> {
        use crate::nvidia_gr::Push;
        if index>=image::COUNT {return Err(HostError::Invalid.into());}
        let mut pushes=alloc::vec::Vec::new();
        // Fill all usable ring slots on the first dispatch, crossing wrap with
        // an incomplete method split between two different GPFIFO entries.
        if index==0 {pushes.resize(508,Push {address:self.push_va,bytes:4,incomplete:false,no_prefetch:false});}
        let address=self.push_va+16+index as u64*16;
        pushes.push(Push {address,bytes:8,incomplete:true,no_prefetch:false});
        pushes.push(Push {address:address+8,bytes:8,incomplete:false,no_prefetch:true});
        Ok(pushes)
    }
    /// Caller has observed shader completion plus FIFO drain (or not submitted).
    pub(super) fn verify(&self,completed:usize)->Result<(),Error> {
        self.verify_buffer(&self.result,completed)?;
        if self.rebound {self.verify_buffer(self.spare.as_ref().ok_or(HostError::Invalid)?,image::COUNT)?;}
        Ok(())
    }
    fn verify_buffer(&self,buffer:&RetainedBuffer,completed:usize)->Result<(),Error> {
        if completed>image::COUNT {return Err(HostError::Invalid.into());}
        for i in 0..1024 {
            let observed=super::read_display_notifier(buffer,i*4)?;
            let expected=if i<2 && completed>=i+2 {image::VALUES[i]}
                else if (2..2+completed).contains(&i) {(i-1) as u32}else{0xa5a5a5a5};
            if observed!=expected {return Err(Error::Data {address:image::RESULT,word:i,expected,observed});}
        }
        Ok(())
    }
    pub(super) fn replacement(&mut self)->Result<(u64,u64,u64),Error> {
        if self.rebound {return Err(HostError::Invalid.into());}
        self.verify(image::COUNT)?;
        if self.spare.is_some() {return Err(HostError::Invalid.into());}
        // Allocate only after the original queue has executed and drained.
        let pages=self.frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=self.domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        cpu.as_bytes_mut().fill(0xa5);let address=cpu.address().get();
        self.spare=Some(cpu.publish());
        Ok((image::RESULT,self.result.address().get(),address))
    }
    /// Caller has drained all shaders and FIFO reads before CPU reuse.
    pub(super) unsafe fn reset_result(&mut self)->Result<(),Error> {
        for offset in (0..self.result.len()).step_by(2) {
            // SAFETY: caller guarantees no concurrent GPU access.
            unsafe {self.result.write_u16(offset,0xa5a5)}.map_err(|_|HostError::Denied)?;
        }
        self.result.before_doorbell();Ok(())
    }
    pub(super) fn push_buffer(&self)->&RetainedBuffer {&self.push}
    pub(super) fn commit_replacement(&mut self,push_va:u64) {
        self.push_va=push_va;
        core::mem::swap(&mut self.result,self.spare.as_mut().expect("prepared replacement"));self.rebound=true;
    }
    pub(super) unsafe fn reclaim_quiesced(self) {
        // SAFETY: caller has revoked the common context by final requester FLR.
        unsafe {drop(self.code.reclaim_quiesced());drop(self.qmd.reclaim_quiesced());drop(self.result.reclaim_quiesced());drop(self.push.reclaim_quiesced());if let Some(spare)=self.spare {drop(spare.reclaim_quiesced());}}
    }
}
