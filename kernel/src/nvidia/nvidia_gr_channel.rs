//! Retained command/context storage and asynchronous GR queue progress.
//! RM channel creation/destruction remains under the firmware queue owner.
#![deny(unsafe_op_in_unsafe_fn)]
use crate::derpl_bridge::nvidia_gpu_ctrl as ctrl;
use super::{Error,RetainedBuffer,gr_context,channel,Ledger,Key};
use aluminos_acpi::host::{Host,HostError};
use crate::{nvidia_ce as ce,nvidia_gr as gr,nvidia_gpu_vm as vm};

const PENDING_CAPACITY: usize = 32;
const QUARANTINE: u32 = 5;

// Only this owner releases the numeric slot. DMA backing has its own lifetime.
struct Control { id:u64, epoch:Option<u64> }

impl Control {
    fn open(epoch:Option<u64>,class:gr::Class,instance:u64,method_bytes:usize)->Result<Self,Error> {
        let r=ctrl::nvctrl_open(epoch.unwrap_or(0),class.id(),instance,method_bytes as u64);
        check(r.error)?;
        Ok(Self {id:r.id,epoch})
    }
    fn event(&self,event:u32,value:u32)->ctrl::Receipt {
        ctrl::nvctrl_gr(self.id,event,value,0,0)
    }
    fn snapshot(&self)->ctrl::Receipt {self.event(0,0)}
    fn close(&mut self)->Result<(),Error> {
        if self.id!=0 {
            check(self.event(10,1).error)?;
            self.id=0;
        }
        Ok(())
    }
    fn fault(&self) {
        self.event(9,0);
        if let Some(epoch)=self.epoch {channel::fault(epoch,channel::GR);}
    }
    fn edit(&self)->Result<Edit<'_>,Error> {
        check(self.event(13,0).error)?;
        Ok(Edit(Some(self)))
    }
}
impl Drop for Control {
    fn drop(&mut self) {let _=self.close();}
}

// A partial PTE change leaves both owners quarantined through requester reset.
struct Edit<'a>(Option<&'a Control>);
impl Edit<'_> {
    fn finish(mut self)->Result<(),Error> {
        check(self.0.unwrap().event(14,0).error)?;
        self.0=None;
        Ok(())
    }
}
impl Drop for Edit<'_> {
    fn drop(&mut self) {
        if let Some(control)=self.0 {control.fault();}
    }
}

fn check(status:u32)->Result<(),Error> {
    match status {
        0=>Ok(()),
        ctrl::BUSY|ctrl::FAULT=>Err(HostError::Denied.into()),
        _=>Err(HostError::Invalid.into()),
    }
}

fn mapping(op:u32,m:ctrl::Mapping)->Result<ctrl::Edit,Error> {
    let edit=ctrl::nvctrl_mapping(op,m);
    check(edit.error)?;
    Ok(edit)
}

pub(super) struct Channel {
    control:Control,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    commands:RetainedBuffer,methods:RetainedBuffer,context:gr_context::Context,
    entries:alloc::vec::Vec<u64>,
    pushes:alloc::vec::Vec<ctrl::Push>,
    ranges:alloc::vec::Vec<ctrl::Resident>,
    memory:alloc::vec::Vec<gr_context::Memory>,vram:alloc::vec::Vec<Vram>,views:alloc::vec::Vec<View>,
    retained_scanout:alloc::vec::Vec<Vram>,
    probe_alias:Option<crate::nvidia_gpu_va::Lease>,
    instance:u64,class:gr::Class,
    compute:Option<super::compute_memory::ComputeMemory>,
}
struct Vram {lease:crate::nvidia_gpu_va::Lease,physical:u64,handle:u32,bytes:u64,size:vm::LeafSize,kind:u8}
struct View {lease:crate::nvidia_gpu_va::Lease,kind:u8,bindings:crate::nvidia_gpu_bindings::Bindings}
impl Channel {
    pub(super) fn memory_budget(&self)->(u64,u64) { self.context.memory_budget() }

    pub(super) fn residency(&self)->(usize,usize,usize,u64,u64) {
        (self.memory.len(),self.vram.len(),self.views.len(),self.context.storage().1,
            self.memory.iter().map(|m|m.buffer.len() as u64).sum())
    }
    const FIFO_OFFSET:usize=(PENDING_CAPACITY*Self::COMPLETION_STRIDE).next_multiple_of(4096);
    const FENCE_OFFSET:usize=Self::FIFO_OFFSET+4096;
    const FENCE:u64=ce::PUSH+Self::FIFO_OFFSET as u64;
    const COMPLETION_STRIDE:usize=256;
    const FENCE_STRIDE:usize=16;
    pub(super) fn prepare(device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost,domain:&'static crate::dma::Domain<'static,'static>,
        frames:&'static crate::frame_owner::Frames,info:&[u8],method_bytes:usize,
        instance:u64,class:gr::Class,probe_compute:bool)->Result<Self,Error> {
        Self::prepare_with_scratch(device,host,domain,frames,info,method_bytes,instance,class,&[],probe_compute,None)
    }
    pub(super) fn prepare_with_scratch(device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost,domain:&'static crate::dma::Domain<'static,'static>,
        frames:&'static crate::frame_owner::Frames,info:&[u8],method_bytes:usize,
        instance:u64,class:gr::Class,scratch:&[(u16,u64,u64)],probe_compute:bool,epoch:Option<u64>)->Result<Self,Error> {
        let control=Control::open(epoch,class,instance,method_bytes)?;
        let allocate=|bytes:usize|->Result<RetainedBuffer,Error> {
            let pages=frames.allocate(bytes.div_ceil(4096) as u64,1).map_err(|_|HostError::NoMemory)?;
            let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
            cpu.as_bytes_mut().fill(0);Ok(cpu.publish())
        };
        let commands=allocate(Self::FENCE_OFFSET+4096)?;let methods=allocate(method_bytes)?;
        let mut mappings=alloc::vec![
            vm::Mapping {va:ce::FIFO,physical:commands.address().get()+Self::FIFO_OFFSET as u64,bytes:4096,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:ce::PUSH,physical:commands.address().get(),bytes:Self::FIFO_OFFSET as u64,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:Self::FENCE,physical:commands.address().get()+Self::FENCE_OFFSET as u64,bytes:4096,aperture:vm::Aperture::CoherentRam},
        ];

        let compute=if probe_compute && class==gr::Class::Compute {
            let memory=super::compute_memory::ComputeMemory::prepare(domain,frames)?;
            mappings.extend_from_slice(&memory.mappings());Some(memory)
        }else{None};
        mappings.sort_by_key(|m|m.va);
        // A separate high VA arena, disjoint from context/code/data mappings.
        // These are unmapped reservations; no physical 8 GiB is allocated.
        let windows=gr::ComputeWindows {shared:1<<44,local:(1<<44)+gr::ComputeWindows::BYTES};
        windows.validate().map_err(|_|HostError::Invalid)?;
        let reserved=[vm::Reservation {va:windows.shared,bytes:gr::ComputeWindows::BYTES},
            vm::Reservation {va:windows.local,bytes:gr::ComputeWindows::BYTES}];
        let context=gr_context::Context::prepare_with_scratch(domain,frames,info,0,&mappings,&reserved,1<<32,1<<38,scratch)?;
        Ok(Self {control,device,host,commands,methods,context,instance,class,
            entries:alloc::vec![0;511],pushes:alloc::vec::Vec::with_capacity(510),ranges:alloc::vec::Vec::new(),
            memory:alloc::vec::Vec::new(),vram:alloc::vec::Vec::new(),views:alloc::vec::Vec::new(),
            retained_scanout:alloc::vec::Vec::new(),probe_alias:None,compute})
    }
    /// RM freed the probe channel and switched away from this VM. Keep its DMA
    /// allocations until reset while allowing the next probe to use the slot.
    pub(super) fn finish_probe(&mut self)->Result<(),Error> {
        if self.control.epoch.is_some() {return Err(HostError::Invalid.into());}
        self.require_idle()?;
        self.control.close()
    }
    pub(super) fn graphics_storage(&self)->(usize,u64) {
        assert_eq!(self.class,gr::Class::Graphics);
        let (count,bytes)=self.context.storage();
        (count+2+self.memory.len(),bytes+self.commands.len() as u64+self.methods.len() as u64+self.memory.iter().map(|m|m.buffer.len() as u64).sum::<u64>())
    }
    pub(super) fn require_idle(&self)->Result<(),Error> {
        check(self.control.event(6,0).error)
    }
    pub(super) fn allocate_memory(&mut self,bytes:u64,alignment:u64,ledger:&mut Ledger)->Result<u64,Error> {
        self.require_idle()?;
        ledger.admit(1)?;
        self.memory.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let memory=self.context.allocate_memory(bytes,alignment)?;
        let id=memory.lease.identity();self.memory.push(memory);
        let edit=self.control.edit()?;
        ledger.import(Key::Bo(id))?;
        let memory=self.memory.last().unwrap();
        // SAFETY: this channel is drained and retains the backing even on error.
        unsafe {self.context.set_ram_binding(&memory.lease,0,&memory.buffer,0,bytes,0,true)?;}
        self.invalidate_vm()?;edit.finish()?;Ok(id)
    }
    /// CPU pointer is stable until free_memory or channel teardown. Its user
    /// must synchronize host access against GPU commands, like Vulkan mappings.
    pub(super) fn memory_map(&self,id:u64)->Result<(u64,*mut u8,usize),Error> {
        self.require_idle()?;
        let memory=self.memory.iter().find(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        Ok((memory.lease.address(),memory.cpu as *mut u8,memory.buffer.len()))
    }
    /// RM owner retains handle even if page-table construction fails.
    pub(super) unsafe fn attach_vram(&mut self,physical:u64,bytes:u64,alignment:u64,handle:u32)->Result<(u64,u64),Error> {
        // SAFETY: preserve the original retained owner contract and 4KiB default.
        unsafe {self.attach_vram_sized(physical,bytes,alignment,handle,vm::LeafSize::Small4K)}
    }
    pub(super) unsafe fn attach_vram_sized(&mut self,physical:u64,bytes:u64,alignment:u64,handle:u32,size:vm::LeafSize)->Result<(u64,u64),Error> {
        self.require_idle()?;
        let plan=mapping(0,ctrl::Mapping {physical,bytes,alignment,handle,big:size==vm::LeafSize::Big64K,..Default::default()})?;
        self.vram.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let lease=self.context.allocate_va(plan.bytes,plan.alignment,vm::VA_BASE..vm::VA_LIMIT,None)?;
        let result=(lease.identity(),lease.address());self.vram.push(Vram {lease,physical,handle,bytes,size,kind:0});
        let edit=self.control.edit()?;
        let m=self.vram.last().unwrap();
        unsafe {self.context.set_physical_binding_sized(&m.lease,0,bytes,vm::Page {physical,aperture:vm::Aperture::Vram,kind:0,raw_compressed:false},true,size)?;}
        self.invalidate_vm()?;edit.finish()?;Ok(result)
    }
    pub(super) fn vram_extent(&self,id:u64)->Option<(u64,u64,u8)> {
        self.vram.iter().find(|m|m.lease.identity()==id).map(|m|(m.lease.address(),m.bytes,m.kind))
    }
    /// The retained owner has revoked all users and owns scrub/tag policy.
    /// Never publish plain and compressed aliases simultaneously.
    pub(super) unsafe fn retag_vram(&mut self,id:u64,kind:u8)->Result<(),Error> {
        self.require_idle()?;
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        let m=&self.vram[index];
        mapping(1,ctrl::Mapping {bytes:m.bytes,big:m.size==vm::LeafSize::Big64K,kind:m.kind.into(),next_kind:kind.into(),
            referenced:self.views.iter().any(|v|v.bindings.references(id)),..Default::default()})?;
        let edit=self.control.edit()?;
        {
            let m=&self.vram[index];
            let page=vm::Page {physical:m.physical,aperture:vm::Aperture::Vram,kind:m.kind,raw_compressed:m.kind!=0};
            unsafe {self.context.set_physical_binding_sized(&m.lease,0,m.bytes,page,false,m.size)?;}
        }
        self.invalidate_vm()?;
        {
            let m=&self.vram[index];
            let page=vm::Page {physical:m.physical,aperture:vm::Aperture::Vram,kind,raw_compressed:kind!=0};
            unsafe {self.context.set_physical_binding_sized(&m.lease,0,m.bytes,page,true,m.size)?;}
        }
        self.invalidate_vm()?;
        self.vram[index].kind=kind;edit.finish()?;Ok(())
    }
    pub(super) fn vram_handle(&self,id:u64)->Option<u32> {
        self.vram.iter().find(|m|m.lease.identity()==id).map(|m|m.handle)
    }
    /// Display-owned backing outlives the render VM. Reuse its translation,
    /// but mint a fresh client identity; retired imports stay inaccessible.
    pub(super) unsafe fn acquire_scanout_mapping(&mut self,physical:u64,bytes:u64,handle:u32)->Result<(u64,u64),Error> {
        self.require_idle()?;
        let Some(index)=self.retained_scanout.iter().position(|m|m.physical==physical && m.bytes==bytes && m.handle==handle && m.size==vm::LeafSize::Small4K) else {
            // SAFETY: caller retains this display backing until VM teardown.
            return unsafe {self.attach_vram(physical,bytes,4096,handle)};
        };
        self.vram.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let lease=self.context.renew_va(&self.retained_scanout[index].lease)?;
        let mut mapping=self.retained_scanout.swap_remove(index);
        mapping.lease=lease;
        let result=(mapping.lease.identity(),mapping.lease.address());
        self.vram.push(mapping);Ok(result)
    }
    /// Caller excludes future GPU references; aliases and pending commands
    /// prevent retirement. Cached translations die with the external VM root.
    pub(super) unsafe fn retain_scanout_mapping(&mut self,id:u64)->Result<(),Error> {
        self.require_idle()?;
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        mapping(3,ctrl::Mapping {bytes:self.vram[index].bytes,
            referenced:self.views.iter().any(|v|v.bindings.references(id)),..Default::default()})?;
        self.retained_scanout.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        self.retained_scanout.push(self.vram.swap_remove(index));Ok(())
    }
    pub(super) fn vram_physical(&self,id:u64)->Result<u64,Error> {
        self.vram.iter().find(|m|m.lease.identity()==id).map(|m|m.physical).ok_or(HostError::Invalid.into())
    }
    pub(super) fn memory_physical(&self,id:u64)->Result<u64,Error> {
        self.memory.iter().find(|m|m.lease.identity()==id).map(|m|m.buffer.address().get()).ok_or(HostError::Invalid.into())
    }
    pub(super) fn memory_publish(&self,id:u64)->Result<(),Error> {
        self.memory.iter().find(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?.buffer.before_doorbell();Ok(())
    }
    /// RM must free physical backing only after this succeeds.
    pub(super) unsafe fn detach_vram(&mut self,id:u64,ledger:&mut Ledger)->Result<(),Error> {
        self.require_idle()?;
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        mapping(2,ctrl::Mapping {bytes:self.vram[index].bytes,
            referenced:self.views.iter().any(|v|v.bindings.references(id)),..Default::default()})?;
        ledger.unpin(Key::Bo(id))?;
        let edit=self.control.edit()?;let m=&self.vram[index];
        unsafe {self.context.set_physical_binding_sized(&m.lease,0,m.bytes,vm::Page {physical:m.physical,aperture:vm::Aperture::Vram,kind:m.kind,raw_compressed:m.kind!=0},false,m.size)?;}
        self.invalidate_vm()?;
        unsafe {self.context.release_va_sized(&self.vram[index].lease,self.vram[index].size)?;}
        self.vram.swap_remove(index);edit.finish()?;Ok(())
    }
    fn backing(&self,id:u64)->Result<(u64,u64,vm::Aperture),Error> {
        if let Some(m)=self.memory.iter().find(|m|m.lease.identity()==id) {
            return Ok((m.buffer.address().get(),m.lease.bytes(),vm::Aperture::CoherentRam));
        }
        let m=self.vram.iter().find(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        // No 4KiB image-view aliases onto typed big-page backing.
        if m.size!=vm::LeafSize::Small4K {return Err(HostError::Denied.into());}
        Ok((m.physical,m.bytes,vm::Aperture::Vram))
    }
    pub(super) fn allocate_view(&mut self,bytes:u64,alignment:u64,kind:u8,fixed:Option<u64>)->Result<(u64,u64),Error> {
        self.require_idle()?;
        mapping(4,ctrl::Mapping {bytes,alignment,kind:kind.into(),..Default::default()})?;
        let bindings=crate::nvidia_gpu_bindings::Bindings::new(bytes).map_err(|_|HostError::Invalid)?;
        self.views.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let lease=self.context.allocate_va(bytes,alignment,vm::VA_BASE..vm::VA_LIMIT,fixed)?;
        let result=(lease.identity(),lease.address());self.views.push(View {lease,kind,bindings});Ok(result)
    }
    /// The caller excludes all concurrent/future users of the affected range.
    /// Existing submissions have drained; both old/new backing stays owned.
    pub(super) unsafe fn bind_view(&mut self,id:u64,offset:u64,bytes:u64,memory:Option<(u64,u64)>)->Result<(),Error> {
        self.require_idle()?;
        let index=self.views.iter().position(|v|v.lease.identity()==id).ok_or(HostError::Invalid)?;
        let new=if let Some((id,at))=memory {
            Some((id,at,self.backing(id)?.1))
        }else{None};
        let view=&self.views[index];
        let (backing,backing_offset,backing_size)=new.unwrap_or_default();
        mapping(5,ctrl::Mapping {bytes:view.lease.bytes(),kind:view.kind.into(),offset,length:bytes,
            backing,backing_offset,backing_size,..Default::default()})?;
        let plan=self.views[index].bindings.replace(offset,bytes,new).map_err(|e|match e {
            crate::nvidia_gpu_bindings::Error::Invalid=>HostError::Invalid,crate::nvidia_gpu_bindings::Error::NoMemory=>HostError::NoMemory})?;
        let edit=self.control.edit()?;
        let view=&self.views[index];
        for old in &plan.removed {
            let (physical,_,aperture)=self.backing(old.memory)?;
            // SAFETY: idle VM, live ledger/backing retained through invalidation.
            unsafe {self.context.set_physical_binding(&view.lease,old.offset,old.bytes,vm::Page {physical:physical+old.memory_offset,aperture,kind:view.kind,raw_compressed:false},false)?;}
        }
        if let Some((id,at,_))=new {
            let (physical,_,aperture)=self.backing(id)?;
            unsafe {self.context.set_physical_binding(&view.lease,offset,bytes,vm::Page {physical:physical+at,aperture,kind:view.kind,raw_compressed:false},true)?;}
        }
        self.invalidate_vm()?;
        self.views[index].bindings.commit(plan);edit.finish()?;Ok(())
    }
    pub(super) unsafe fn free_view(&mut self,id:u64)->Result<(),Error> {
        self.require_idle()?;
        let index=self.views.iter().position(|v|v.lease.identity()==id).ok_or(HostError::Invalid)?;
        let view=&self.views[index];
        mapping(6,ctrl::Mapping {bytes:view.lease.bytes(),referenced:!view.bindings.entries().is_empty(),..Default::default()})?;
        let edit=self.control.edit()?;
        // SAFETY: no binding remains and every prior unmap was invalidated.
        unsafe {self.context.release_va(&self.views[index].lease)?;}
        self.views.swap_remove(index);edit.finish()?;Ok(())
    }
    /// Caller has released all command references that could be submitted later.
    pub(super) unsafe fn free_memory(&mut self,id:u64,ledger:&mut Ledger)->Result<(),Error> {
        self.require_idle()?;
        if self.views.iter().any(|v|v.bindings.references(id)) {return Err(HostError::Denied.into());}
        let index=self.memory.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        ledger.unpin(Key::Bo(id))?;
        let edit=self.control.edit()?;
        let memory=&self.memory[index];
        // SAFETY: drained queue and backing retained through unmap/invalidation.
        unsafe {self.context.set_ram_binding(&memory.lease,0,&memory.buffer,0,memory.lease.bytes(),0,false)?;}
        self.invalidate_vm()?;
        // SAFETY: no translations or in-flight references remain.
        unsafe {self.context.release_va(&self.memory[index].lease)?;}
        let memory=self.memory.swap_remove(index);
        // SAFETY: the caller also excludes future resubmission of stale commands.
        unsafe {drop(memory.buffer.reclaim_quiesced());}
        edit.finish()?;Ok(())
    }
    pub(super) fn root(&self)->u64 {self.context.root()}
    pub(super) fn methods(&self)->u64 {self.methods.address().get()}
    pub(super) fn promotion(&self,client:u32,channel:u32)->Result<[u8;560],Error> {self.context.promotion(client,channel)}
    /// Called once after the firmware owner creates and enables this channel.
    pub(super) fn activate_compute(&mut self,class_engine:u32)->Result<(),Error> {
        check(self.control.event(1,class_engine).error)
    }
    pub(super) fn activate_copy(&mut self,class_engine:u32)->Result<(),Error> {
        check(self.control.event(2,class_engine).error)
    }
    pub(super) fn activate(&mut self,class_engine:u32,token:u32)->Result<(),Error> {
        check(ctrl::nvctrl_gr(self.control.id,3,class_engine,token,0).error)
    }
    pub(super) fn enable_completion_wake(&mut self)->Result<(),Error> {
        check(self.control.event(4,0).error)
    }
    fn userd(&self,offset:usize,write:Option<u32>)->Result<u32,Error> {
        let mut bus=self.device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;
        bus.write32(0x700,(saved&0xfc000000)|((self.instance>>16) as u32))?;drop(bus);
        let result=(|| {
            let mut bar=self.device.bar_window(0,0x701000,4096)?;
            if let Some(value)=write {bar.write32(offset,value)?;}
            Ok(bar.read32(offset)?)
        })();
        let mut bus=self.device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
        result
    }
    /// An ordered completion submission. Compute waits for shader idle first.
    /// No caller spins here; storage remains immutable until poll completes.
    pub(super) fn begin_completion(&mut self,ledger:Option<&Ledger>)->Result<(),Error> {self.begin(&[],ledger)}

    pub(super) fn begin_probe(&mut self,index:usize)->Result<(),Error> {
        let pushes=self.compute.as_ref().ok_or(HostError::Invalid)?.pushes(index)?;
        self.begin(&pushes,None)
    }

    pub(super) fn verify_probe(&self,completed:usize)->Result<(),Error> {
        self.require_idle()?;
        self.compute.as_ref().ok_or(HostError::Invalid)?.verify(completed)
    }

    pub(super) fn rebind_probe(&mut self)->Result<(),Error> {
        self.require_idle()?;
        if self.completed()==0 {return Err(HostError::Denied.into());}
        let (va,old,new)=self.compute.as_mut().ok_or(HostError::Invalid)?.replacement()?;
        let edit=self.control.edit()?;
        // SAFETY: this owner has one drained channel, retains both allocations,
        // and remains poisoned if invalidation fails. Teardown still uses FLR.
        unsafe {self.context.set_idle_pages(va,4096,vm::Page::coherent(old),false,vm::LeafSize::Small4K)?;}
        self.invalidate_vm()?;
        // No GPU submission is admitted while the VA is absent. Requiring a
        // zero old PTE also checks that unmap actually removed the old mapping.
        unsafe {self.context.set_idle_pages(va,4096,vm::Page::coherent(new),true,vm::LeafSize::Small4K)?;}
        // Request the engine's 40-bit command range above the original tree.
        // The allocator excludes all initial mappings and GR/window arenas.
        let alias=self.context.allocate_va(4096,4096,(1<<39)..(1<<40),None)?;
        let new_va=alias.address();
        self.probe_alias=Some(alias);
        // Reject out-of-resource offsets and unsupported image kinds before
        // touching any PTE; the following valid bind proves no partial mapping.
        for (offset,memory_offset,kind) in [(4096,0,0),(0,4096,0),(0,0,7)] {
            // SAFETY: the same stopped VM retains the command buffer.
            if unsafe {self.context.set_ram_binding(self.probe_alias.as_ref().unwrap(),offset,
                self.compute.as_ref().ok_or(HostError::Invalid)?.push_buffer(),memory_offset,4096,kind,true)}.is_ok() {
                return Err(HostError::Invalid.into());
            }
        }
        // SAFETY: the same stopped VM owner retains the immutable command page.
        unsafe {self.context.set_ram_binding(self.probe_alias.as_ref().unwrap(),0,
            self.compute.as_ref().ok_or(HostError::Invalid)?.push_buffer(),0,4096,0,true)?;}
        self.invalidate_vm()?;
        self.compute.as_mut().ok_or(HostError::Invalid)?.commit_replacement(new_va);
        edit.finish()?;Ok(())
    }

    pub(super) fn recycle_probe_alias(&mut self)->Result<(),Error> {
        self.require_idle()?;
        let edit=self.control.edit()?;
        let lease=self.probe_alias.as_ref().ok_or(HostError::Invalid)?;
        let address=lease.address();
        // SAFETY: queue drained; the command allocation remains owned throughout.
        unsafe {
            // A mapped VA must never become available to another resource.
            if self.context.release_va(lease).is_ok() {return Err(HostError::Invalid.into());}
            self.context.set_ram_binding(lease,0,self.compute.as_ref().ok_or(HostError::Invalid)?.push_buffer(),0,4096,0,false)?;
        }
        self.invalidate_vm()?;
        // SAFETY: all leaves are absent and the physical-root invalidate finished.
        unsafe {self.context.release_va(self.probe_alias.as_ref().unwrap())?;}
        let lease=self.context.allocate_va(4096,4096,(1<<39)..(1<<40),Some(address))?;
        self.probe_alias=Some(lease);
        // SAFETY: still idle, and this owner retains the same command buffer.
        unsafe {self.context.set_ram_binding(self.probe_alias.as_ref().unwrap(),0,
            self.compute.as_ref().ok_or(HostError::Invalid)?.push_buffer(),0,4096,0,true)?;}
        self.invalidate_vm()?;
        // SAFETY: the queue is still stopped; clear prior outputs so another
        // execution must write fresh shader results after VA reuse.
        unsafe {self.compute.as_mut().ok_or(HostError::Invalid)?.reset_result()?;}
        edit.finish()?;Ok(())
    }
    fn invalidate_vm(&self)->Result<(),Error> {
        // The RM VASpace invalidate walks RM-owned tables and does not cover
        // our external root. Target its physical PDB through the PF MMU port.
        let [pdb,upper,command]=vm::invalidate_pdb(self.root()).map_err(|_|HostError::Invalid)?;
        let mut port=super::Falcon {bar:self.device.bar_window(0,0xb83000,4096)?,host:self.host};
        crate::nvidia_falcon::wait(&mut port,0xb0,1<<31,0)?;
        port.bar.write32(0xa0,pdb)?;port.bar.write32(0xa4,upper)?;
        port.bar.write32(0xb0,command)?;
        crate::nvidia_falcon::wait(&mut port,0xb0,1<<31,0)?;
        Ok(())
    }
    /// Copy the VM owner's current leases and aliases into reusable ABI storage.
    /// Binding offsets within each view are already ordered by the VM ledger.
    fn stage_inputs(&mut self,pushes:&[gr::Push],ledger:Option<&Ledger>)->Result<(),Error> {
        if ledger.map(|l|l.epoch)!=self.control.epoch || pushes.len()>=self.entries.len() {
            return Err(HostError::Invalid.into());
        }
        self.pushes.clear();
        self.pushes.extend(pushes.iter().map(|p|ctrl::Push {address:p.address,bytes:p.bytes,
            flags:u32::from(p.incomplete)|(u32::from(p.no_prefetch)<<1)}));
        self.ranges.clear();
        let Some(ledger)=ledger.filter(|_|!pushes.is_empty()) else {return Ok(());};
        let count=self.memory.len()+self.vram.len()+self.views.iter().map(|v|v.bindings.entries().len()).sum::<usize>();
        self.ranges.try_reserve(count).map_err(|_|HostError::NoMemory)?;
        self.ranges.extend(self.memory.iter().map(|m|ctrl::Resident {
            base:m.lease.address(),bytes:m.lease.bytes(),..Default::default()
        }));
        let displayed=|m:&Vram|ledger.displayed(Key::Bo(m.lease.identity())) || ledger.displayed(Key::Pitch(m.physical));
        self.ranges.extend(self.vram.iter().map(|m|ctrl::Resident {
            base:m.lease.address(),bytes:m.bytes,displayed:displayed(m),kind:m.kind.into(),view:0
        }));
        for view in &self.views {
            for b in view.bindings.entries() {
                let displayed=self.vram.iter().find(|m|m.lease.identity()==b.memory).is_some_and(displayed);
                self.ranges.push(ctrl::Resident {base:view.lease.address()+b.offset,bytes:b.bytes,
                    displayed,kind:view.kind.into(),view:view.lease.identity()});
            }
        }
        Ok(())
    }

    pub(super) fn begin_owned_stream(&mut self,pushes:&[gr::Push],ledger:&Ledger)->Result<(),Error> {
        if pushes.is_empty() {return Err(HostError::Invalid.into());}
        self.begin(pushes,Some(ledger))
    }
    pub(super) fn begin_external_stream(&mut self,pushes:&[gr::Push],ledger:&Ledger)->Result<(),Error> {
        self.stage_inputs(pushes,Some(ledger))?;
        check(ctrl::nvctrl_external(self.control.id,ledger.epoch,&self.pushes,&self.ranges).error)
    }
    /// Release only after the external engine fence AND its FIFO drain.
    pub(super) fn end_external_stream(&mut self) {
        if self.control.event(12,0).error!=0 {self.control.fault();}
    }
    pub(super) fn begin_memory(&mut self,id:u64,offset:usize,bytes:usize,ledger:&Ledger)->Result<(),Error> {
        // Synchronous initializer/scrub callers expect this submission alone.
        self.require_idle()?;
        let memory=self.memory.iter().find(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        if bytes==0 || (offset|bytes)&3!=0 || offset.checked_add(bytes).is_none_or(|end|end>memory.buffer.len()) {
            return Err(HostError::Invalid.into());
        }
        let bytes=u32::try_from(bytes).map_err(|_|HostError::Invalid)?;
        let push=gr::Push {address:memory.lease.address()+offset as u64,bytes,incomplete:false,no_prefetch:false};
        memory.buffer.before_doorbell();self.begin(&[push],Some(ledger))
    }
    pub(super) fn can_begin(&self,push_count:usize)->Result<bool,Error> {
        let n=u32::try_from(push_count).map_err(|_|HostError::Invalid)?;
        match self.control.event(5,n).error {
            ctrl::BUSY=>Ok(false),
            status=>check(status).map(|()|true),
        }
    }
    pub(super) fn attach_vm(&self,ledger:&Ledger,batch:&channel::Batch)->Result<(),Error> {
        ledger.attach_vm(batch,|physical|self.vram.iter().any(|m|m.physical==physical))
    }
    fn begin(&mut self,pushes:&[gr::Push],ledger:Option<&Ledger>)->Result<(),Error> {
        if !self.can_begin(pushes.len())? {return Err(HostError::Denied.into());}
        self.stage_inputs(pushes,ledger)?;
        let get=self.userd(0x88,None).inspect_err(|_|self.control.fault())?;
        let mut words=[0;40];
        let count=pushes.len()+1;
        let r=ctrl::nvctrl_submit(self.control.id,self.control.epoch.unwrap_or(0),get,&self.pushes,
            &self.ranges,&mut self.entries[..count],&mut words);
        if r.error!=0 {
            if r.phase==QUARANTINE {self.control.fault();}
            return check(r.error);
        }
        // The controller now holds a staged receipt. No new work may reuse it
        // if ledger publication, a DMA write, or the doorbell fails.
        self.publish(ledger,r,&words[..r.words as usize]).inspect_err(|_|self.control.fault())
    }

    fn publish(&mut self,ledger:Option<&Ledger>,r:ctrl::Receipt,words:&[u32])->Result<(),Error> {
        let command_base=r.slot as usize*Self::COMPLETION_STRIDE;
        let count=self.pushes.len()+1;
        let mut batch=if let Some(ledger)=ledger {
            let batch=ledger.reserve(channel::GR,r.put,count,r.issued+1,command_base,words.len()*4)?;
            if batch.next!=r.next {return Err(HostError::Invalid.into());}
            if !self.pushes.is_empty() {self.attach_vm(ledger,&batch)?;}
            Some(batch)
        }else{None};

        // Never clear a recycled fence. A prefetched acquire can still need it.
        let mut write=|base:usize,word:u32|->Result<(),Error> {
            // SAFETY: the staged receipt owns the completion slot and FIFO
            // span until PUT publication. The command allocation is retained.
            unsafe {
                self.commands.write_u16(base,word as u16).map_err(|_|HostError::Denied)?;
                self.commands.write_u16(base+2,(word>>16) as u16).map_err(|_|HostError::Denied)?;
            }
            Ok(())
        };
        for (i,&word) in words.iter().enumerate() {write(command_base+i*4,word)?;}
        for (i,&entry) in self.entries[..count].iter().enumerate() {
            let base=Self::FIFO_OFFSET+((r.put as usize+i)%512)*8;
            write(base,entry as u32)?;
            write(base+4,(entry>>32) as u32)?;
        }
        self.commands.before_doorbell();
        if let Some(b)=&mut batch {b.commit()?;}
        let put=self.userd(0x8c,Some(r.next))?;
        let ready=self.control.event(7,put);
        if ready.error!=0 {return Err(HostError::Mapping.into());}
        self.device.bar_window(0,0xbb0000,4096)?.write32(0x90,ready.token)?;
        check(ctrl::nvctrl_gr(self.control.id,8,0,0,self.host.now_ns()).error)?;
        if let Some(b)=batch {b.published();}
        Ok(())
    }

    // Sample exactly the slot that the controller will observe. Engine readiness
    // can advance independently of FIFO retirement and never frees VM backing.
    fn observe(&self,state:ctrl::Receipt,engine_only:bool)->Result<bool,Error> {
        let prior=if engine_only {state.engine} else {state.retired};
        let serial=prior+1;
        let base=Self::FENCE_OFFSET+(prior as usize%PENDING_CAPACITY)*Self::FENCE_STRIDE;
        let mut fences=[0;3];
        let mut get=0;
        if engine_only {
            for (i,fence) in fences.iter_mut().enumerate() {
                *fence=super::read_display_notifier(&self.commands,base+i*4)?;
            }
        } else {
            get=self.userd(0x88,None)?;
        }
        let r=ctrl::nvctrl_poll(self.control.id,serial,engine_only,fences[0],fences[1],fences[2],get,self.host.now_ns());
        match r.error {
            0=>{
                if !engine_only && let Some(epoch)=self.control.epoch {
                    channel::complete(epoch,channel::GR,r.retired,get)?;
                }
                Ok(true)
            },
            ctrl::BUSY=>Ok(false),
            ctrl::CLOCK|ctrl::TIMEOUT=>{
                if engine_only {get=self.userd(0x88,None).unwrap_or(u32::MAX);} else {fences=[serial;3];}
                Err(Error::GrQueue {class:self.class.id(),serial,draining:!engine_only,
                    value:if engine_only {fences[0]} else {get},fences,get,next:r.next,
                    source:if r.error==ctrl::CLOCK {ce::PollError::Clock} else {ce::PollError::Timeout}})
            },
            _=>Err(HostError::Invalid.into()),
        }
    }

    fn advance(&self,target:u32,engine_only:bool)->Result<bool,Error> {
        loop {
            let state=self.control.snapshot();
            if state.phase==QUARANTINE {return Err(HostError::Denied.into());}
            if target==0 || target>state.issued {return Err(HostError::Invalid.into());}
            let prior=if engine_only {state.engine} else {state.retired};
            if target<=prior {return Ok(true);}
            let sample_engine=engine_only || state.engine==state.retired;
            if !self.observe(state,sample_engine).inspect_err(|_|self.control.fault())? {return Ok(false);}
        }
    }
    pub(super) fn poll(&mut self)->Result<bool,Error> {
        let target=self.completed().checked_add(1).ok_or(HostError::Invalid)?;
        self.advance(target,false)
    }
    pub(super) fn poll_engine_serial(&mut self,serial:u32)->Result<bool,Error> {
        self.advance(serial,true)
    }
    pub(super) fn pending_serial(&self)->Option<u32> {
        let r=self.control.snapshot();
        (r.issued!=r.retired).then_some(r.issued)
    }
    pub(super) fn poll_serial(&mut self,serial:u32)->Result<bool,Error> {
        self.advance(serial,false)
    }
    pub(super) fn progress(&mut self)->Result<(u32,u32,u32),Error> {
        let state=self.control.snapshot();
        if state.phase==QUARANTINE {return Err(HostError::Denied.into());}
        if state.issued!=state.retired {
            self.advance(state.issued,true)?;
            self.advance(state.issued,false)?;
        }
        let r=self.control.snapshot();
        Ok((r.issued,r.engine,r.retired))
    }
    pub(super) fn completed(&self)->u32 {self.control.snapshot().retired}
    /// Caller has revoked every RM/firmware/channel reference by final reset.
    pub(super) unsafe fn reclaim_quiesced(self) {
        // SAFETY: caller proves quiescence for all allocations of this channel.
        if let Some(compute)=self.compute {unsafe {compute.reclaim_quiesced();}}
        // SAFETY: the same verified requester quiescence covers all resources.
        for memory in self.memory {unsafe {drop(memory.buffer.reclaim_quiesced());}}
        unsafe {self.context.reclaim_quiesced();drop(self.commands.reclaim_quiesced());drop(self.methods.reclaim_quiesced());}
    }
}
