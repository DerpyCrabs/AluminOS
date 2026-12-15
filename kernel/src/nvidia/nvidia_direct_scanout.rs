//! Display references to application-owned, uncompressed tiled VRAM.
//! Registration pins the allocation independently of Vulkan command references.
use super::*;
use aluminos_acpi::host::{Host,HostError};
use crate::nvidia_display::{self as display,InstanceEntry,BlockLinearSurface};

pub(super) struct Image {
    pub memory:u64,pub output:usize,pub context:u32,surface:BlockLinearSurface,entry:InstanceEntry,
}
impl RetainedDisplay {
    /// Registration is outside the frame path. All display pushers must be
    /// drained and no UPDATE may be pending before publishing a new binding.
    pub fn render_register_direct(&mut self,index:usize,memory:u64,width:u32,height:u32,row_bytes:u32,block_height:u8,bytes:u64)->Result<u32,Error> {
        if self.control.failed || self.presentation.is_some() || self.outputs.iter().any(|o|o.failed || o.pending.is_some())
            || self.render_legacy_output_acquired(index) {return Err(HostError::Denied.into());}
        let output=self.outputs.get(index).ok_or(HostError::Invalid)?;
        if (width,height)!=(output.surface.width,output.surface.height) {return Err(HostError::Invalid.into());}
        let surface=BlockLinearSurface::new(width,height,row_bytes,block_height,bytes).map_err(Error::DisplayCaps)?;
        // Excludes compressed, scratch, imported and CPU-visible allocations.
        let (physical,size)=self.render_direct_allocation(memory)?;
        if bytes>size {return Err(HostError::Invalid.into());}
        let context=self.next_direct_context;
        let next=context.checked_add(1).ok_or(HostError::NoMemory)?;
        let entry=display::instance_entry(&self.display_table,display::Binding {
            client:self.control.client,handle:context,channel:(output.window+1) as u8,address:physical,
            bytes:usize::try_from(bytes).map_err(|_|HostError::Invalid)?,memory:display::Memory::VideoRam,layout:display::Layout::BlockLinear,
        }).map_err(Error::DisplayCaps)?;
        self.direct_images.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        for output in &self.outputs {
            let commands=&output.commands;
            let mut control=commands.device.bar_window(0,commands.bar,4096)?;
            display::drain_ring(||control.read32(4),||commands.host.now_ns(),commands.put as u32,1_000_000_000,10_000_000)
                .map_err(|_|HostError::Timeout)?;
        }
        // Pin before any hardware-visible write. Uncertain publication leaves
        // the device quarantined and the allocation impossible to free.
        self.direct_images.push(Image {memory,output:index,context,surface,entry});
        self.next_direct_context=next;self.control.failed=true;
        self.publish_direct_words(entry.object_offset,&entry.object)?;
        self.publish_direct_words(entry.hash_offset,&entry.hash)?;
        entry.apply(&mut self.display_table).map_err(Error::DisplayCaps)?;
        self.control.failed=false;Ok(context)
    }
    fn publish_direct_words(&mut self,offset:usize,words:&[u32])->Result<(),Error> {
        if offset.checked_add(words.len()*4).is_none_or(|end|end>self.display_instance.len()) {return Err(HostError::Invalid.into());}
        for (i,&value) in words.iter().enumerate() {
            // SAFETY: the owner selected an unused descriptor/hash entry, or
            // a retired entry with no remaining display/command references.
            unsafe {self.display_instance.write_u16(offset+i*4,value as u16)}.map_err(|_|HostError::Denied)?;
            unsafe {self.display_instance.write_u16(offset+i*4+2,(value>>16) as u16)}.map_err(|_|HostError::Denied)?;
        }
        self.display_instance.before_doorbell();Ok(())
    }
    /// # Safety
    /// All GPU writes to this image have completed; exclude subsequent writes
    /// until a later completed flip retires it. Context zero restores the
    /// retained pitch surface before the last application image is released.
    pub unsafe fn render_begin_direct(&mut self,index:usize,context:u32,mode:display::PresentMode)->Result<(),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let output=self.outputs.get(index).ok_or(HostError::Invalid)?;
        if output.failed || output.pending.is_some() || output.direct_pending.is_some()
            || output.direct_current==Some(context) {return Err(HostError::Denied.into());}
        let tiled=if context==0 {
            if output.direct_current.is_none() {return Err(HostError::Invalid.into());}
            None
        } else {
            let image=self.direct_images.iter().find(|i|i.context==context && i.output==index).ok_or(HostError::Invalid)?;
            Some((image.surface,context))
        };
        // A2000 qualification requires a vblank transition when replacing a
        // pitch surface or changing tiled geometry. Subsequent flips with the
        // same layout can use IMMEDIATE; do not impose FIFO on steady frames.
        let transition=match tiled {
            None=>true,
            Some((surface,_))=>self.direct_images.iter()
                .find(|image|Some(image.context)==output.direct_current)
                .is_none_or(|image|image.surface!=surface),
        };
        let mode=if transition {display::PresentMode::Fifo} else {mode};
        self.control.active(self.copy.device,self.copy.host)?;
        self.outputs[index].direct_pending=Some(context);
        let result=self.with_output(index,|view|view.submit_surface_mode(view.current,tiled,mode));
        if result.is_err() {self.control.failed=true;}
        result
    }
    pub fn render_poll_direct(&mut self,index:usize)->Result<Option<u64>,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let context=self.outputs.get(index).and_then(|o|o.direct_pending).ok_or(HostError::Invalid)?;
        let result=(|| {
            if !self.with_output(index,|view|view.poll_commit())? {return Ok(None);}
            self.control.poll_finish(self.copy.device,self.copy.host)?;
            let output=&mut self.outputs[index];
            output.direct_current=(context!=0).then_some(context);output.direct_pending=None;
            Ok(Some(output.stamp))
        })();
        if let Err(error)=result {
            self.control.failed=true;
            return Err(self.direct_failure(index,error));
        }
        result
    }
    fn direct_failure(&self,index:usize,source:Error)->Error {
        crate::application_runtime::record(format_args!("NVIDIA direct flip failed output={index} cause={source:?}"));
        let output=&self.outputs[index];let commands=&output.commands;
        let offset=1024+output.window*32+(output.serial%2) as u32*16;
        let get=commands.device.bar_window(0,commands.bar,4096).and_then(|mut b|b.read32(4)).unwrap_or(u32::MAX);
        let state=commands.device.bar_window(0,0x610000,4096).and_then(|mut b|b.read32(0x664+output.window as usize*4)).unwrap_or(u32::MAX);
        let notifier=core::array::from_fn(|i|read_display_notifier(&self.notifier,offset as usize+i*4).unwrap_or(u32::MAX));
        // Read-only exception words, as decoded by nouveau's MIT gv100_disp_exception.
        // https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/nouveau/nvkm/engine/disp/gv100.c
        let exception=core::array::from_fn(|i|commands.device.bar_window(0,0x611000,4096)
            .and_then(|mut b|b.read32(0x20+(output.window as usize+1)*12+i*4)).unwrap_or(u32::MAX));
        let surface=core::array::from_fn(|i|commands.device.bar_window(0,0x690000+u64::from(output.window)*4096,4096)
            .and_then(|mut b|b.read32([0x224,0x228,0x230,0x240][i])).unwrap_or(u32::MAX));
        Error::DirectFlip {window:output.window,iteration:output.serial as u32,put:commands.put,get,state,notifier,exception,surface}
    }
    pub fn render_unregister_direct(&mut self,context:u32)->Result<(),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let i=self.direct_images.iter().position(|i|i.context==context).ok_or(HostError::Invalid)?;
        let image=&self.direct_images[i];let output=&self.outputs[image.output];
        if output.failed || output.pending.is_some() || output.direct_current==Some(context)
            || output.direct_pending.is_some() {return Err(HostError::Denied.into());}
        let entry=image.entry;
        self.control.failed=true;
        self.publish_direct_words(entry.hash_offset,&[0;2])?;
        self.publish_direct_words(entry.object_offset,&[0;8])?;
        self.display_table[entry.hash_offset..entry.hash_offset+8].fill(0);
        self.display_table[entry.object_offset..entry.object_offset+32].fill(0);
        self.direct_images.swap_remove(i);self.control.failed=false;Ok(())
    }
}
