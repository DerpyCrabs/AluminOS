//! Owned storage for the compiler-generated hardware diagnostic.
use super::{Error,RetainedBuffer,compute_image as image};
use aluminos_acpi::host::HostError;
use crate::nvidia_gpu_vm as vm;
pub(super) struct ComputeMemory {code:RetainedBuffer,qmd:RetainedBuffer,result:RetainedBuffer}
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
        Ok(Self {code,qmd,result})
    }
    pub(super) fn mappings(&self)->[vm::Mapping;3] {
        [(image::QMD,&self.qmd),(image::RESULT,&self.result),(image::CODE,&self.code)]
            .map(|(va,buffer)|vm::Mapping {va,physical:buffer.address().get(),bytes:buffer.len() as u64,aperture:vm::Aperture::CoherentRam})
    }
    pub(super) fn qmd(&self,index:usize)->Result<u64,Error> {
        if index>=image::COUNT {return Err(HostError::Invalid.into());}Ok(image::QMD+index as u64*256)
    }
    /// Caller has observed shader completion plus FIFO drain (or not submitted).
    pub(super) fn verify(&self,completed:usize)->Result<(),Error> {
        if completed>image::COUNT {return Err(HostError::Invalid.into());}
        for i in 0..1024 {
            let observed=super::read_display_notifier(&self.result,i*4)?;
            let expected=if i<2 && completed>=i+2 {image::VALUES[i]}
                else if (2..2+completed).contains(&i) {(i-1) as u32}else{0xa5a5a5a5};
            if observed!=expected {return Err(Error::Data {address:image::RESULT,word:i,expected,observed});}
        }
        Ok(())
    }
    pub(super) unsafe fn reclaim_quiesced(self) {
        // SAFETY: caller has revoked the common context by final requester FLR.
        unsafe {drop(self.code.reclaim_quiesced());drop(self.qmd.reclaim_quiesced());drop(self.result.reclaim_quiesced());}
    }
}
