//! Retained command/context storage and asynchronous GR queue progress.
//! RM channel creation/destruction remains under the firmware queue owner.
#![deny(unsafe_op_in_unsafe_fn)]
use super::{Error,RetainedBuffer,gr_context,channel,Ledger,Key};
use aluminos_acpi::host::{Host,HostError};
use crate::{nvidia_ce as ce,nvidia_gr as gr,nvidia_gpu_vm as vm};

const PENDING_CAPACITY: usize = 32;

pub(super) struct Channel {
    // Only the disposable, non-retained bring-up probe has no device ledger.
    epoch:Option<u64>,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    commands:RetainedBuffer,methods:RetainedBuffer,context:gr_context::Context,
    entries:alloc::vec::Vec<[u32;2]>,
    memory:alloc::vec::Vec<gr_context::Memory>,vram:alloc::vec::Vec<Vram>,views:alloc::vec::Vec<View>,
    retained_scanout:alloc::vec::Vec<Vram>,
    probe_alias:Option<crate::nvidia_gpu_va::Lease>,
    instance:u64,class:gr::Class,class_engine:u32,compute_engine:Option<u32>,copy_engine:Option<u32>,token:Option<u32>,
    compute:Option<super::compute_memory::ComputeMemory>,
    put:u32,serial:u32,engine_serial:u32,issued:u32,produced:u64,retired:u64,pending:[Option<Pending>;PENDING_CAPACITY],pending_head:usize,pending_len:usize,external_busy:bool,wake_completion:bool,failed:bool,windows:gr::ComputeWindows,
}
struct Vram {lease:crate::nvidia_gpu_va::Lease,physical:u64,handle:u32,bytes:u64,size:vm::LeafSize,kind:u8}
struct View {lease:crate::nvidia_gpu_va::Lease,kind:u8,bindings:crate::nvidia_gpu_bindings::Bindings}
struct Pending {next:u32,end:u64,serial:u32,fenced:bool,completion:ce::ValueCompletion}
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
        if method_bytes==0 || method_bytes>1<<20 || instance==0 || instance&65535!=0
            || instance.checked_add(8192).is_none_or(|end|end>1<<37) {return Err(HostError::Invalid.into());}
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
        Ok(Self {epoch,device,host,commands,methods,context,instance,class,class_engine:0,compute_engine:None,copy_engine:None,token:None,
            entries:alloc::vec![[0;2];511],memory:alloc::vec::Vec::new(),vram:alloc::vec::Vec::new(),views:alloc::vec::Vec::new(),retained_scanout:alloc::vec::Vec::new(),
            probe_alias:None,
            put:0,serial:0,engine_serial:0,issued:0,produced:0,retired:0,pending:core::array::from_fn(|_|None),pending_head:0,pending_len:0,external_busy:false,wake_completion:false,failed:false,windows,
            compute})
    }
    pub(super) fn graphics_storage(&self)->(usize,u64) {
        assert_eq!(self.class,gr::Class::Graphics);
        let (count,bytes)=self.context.storage();
        (count+2+self.memory.len(),bytes+self.commands.len() as u64+self.methods.len() as u64+self.memory.iter().map(|m|m.buffer.len() as u64).sum::<u64>())
    }
    pub(super) fn require_idle(&self)->Result<(),Error> {
        if self.failed || self.pending_len!=0 || self.external_busy {return Err(HostError::Denied.into());}
        Ok(())
    }
    pub(super) fn allocate_memory(&mut self,bytes:u64,alignment:u64,ledger:&mut Ledger)->Result<u64,Error> {
        self.require_idle()?;
        ledger.admit(1)?;
        self.memory.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let memory=self.context.allocate_memory(bytes,alignment)?;
        let id=memory.lease.identity();self.memory.push(memory);
        self.failed=true;
        ledger.import(Key::Bo(id))?;
        let memory=self.memory.last().unwrap();
        // SAFETY: this channel is drained and retains the backing even on error.
        unsafe {self.context.set_ram_binding(&memory.lease,0,&memory.buffer,0,bytes,0,true)?;}
        self.invalidate_vm()?;self.failed=false;Ok(id)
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
        if handle==0 || bytes==0 || (bytes|physical)&(size.bytes()-1)!=0 || alignment<size.bytes() || !alignment.is_power_of_two() {return Err(HostError::Invalid.into());}
        self.vram.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let (reserved,alignment)=if size==vm::LeafSize::Big64K {
            (bytes.checked_add((1<<21)-1).ok_or(HostError::Invalid)?&!((1<<21)-1),alignment.max(1<<21))
        }else{(bytes,alignment)};
        let lease=self.context.allocate_va(reserved,alignment,vm::VA_BASE..vm::VA_LIMIT,None)?;
        let result=(lease.identity(),lease.address());self.vram.push(Vram {lease,physical,handle,bytes,size,kind:0});
        self.failed=true;
        let m=self.vram.last().unwrap();
        unsafe {self.context.set_physical_binding_sized(&m.lease,0,bytes,vm::Page {physical,aperture:vm::Aperture::Vram,kind:0,raw_compressed:false},true,size)?;}
        self.invalidate_vm()?;self.failed=false;Ok(result)
    }
    pub(super) fn vram_extent(&self,id:u64)->Option<(u64,u64,u8)> {
        self.vram.iter().find(|m|m.lease.identity()==id).map(|m|(m.lease.address(),m.bytes,m.kind))
    }
    /// The retained owner has revoked all users and owns scrub/tag policy.
    /// Never publish plain and compressed aliases simultaneously.
    pub(super) unsafe fn retag_vram(&mut self,id:u64,kind:u8)->Result<(),Error> {
        self.require_idle()?;
        if self.views.iter().any(|v|v.bindings.references(id)) {return Err(HostError::Denied.into());}
        if kind!=0 && !matches!(kind,8|0xa..=0xe) {return Err(HostError::Invalid.into());}
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        if self.vram[index].size!=vm::LeafSize::Big64K || self.vram[index].kind==kind {return Err(HostError::Invalid.into());}
        self.failed=true;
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
        self.vram[index].kind=kind;self.failed=false;Ok(())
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
        if self.views.iter().any(|v|v.bindings.references(id)) {return Err(HostError::Denied.into());}
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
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
        if self.views.iter().any(|v|v.bindings.references(id)) {return Err(HostError::Denied.into());}
        let index=self.vram.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        ledger.unpin(Key::Bo(id))?;
        self.failed=true;let m=&self.vram[index];
        unsafe {self.context.set_physical_binding_sized(&m.lease,0,m.bytes,vm::Page {physical:m.physical,aperture:vm::Aperture::Vram,kind:m.kind,raw_compressed:m.kind!=0},false,m.size)?;}
        self.invalidate_vm()?;
        unsafe {self.context.release_va_sized(&self.vram[index].lease,self.vram[index].size)?;}
        self.vram.swap_remove(index);self.failed=false;Ok(())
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
        if kind>6 {return Err(HostError::Invalid.into());}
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
        let plan=self.views[index].bindings.replace(offset,bytes,new).map_err(|e|match e {
            crate::nvidia_gpu_bindings::Error::Invalid=>HostError::Invalid,crate::nvidia_gpu_bindings::Error::NoMemory=>HostError::NoMemory})?;
        self.failed=true;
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
        self.views[index].bindings.commit(plan);self.failed=false;Ok(())
    }
    pub(super) unsafe fn free_view(&mut self,id:u64)->Result<(),Error> {
        self.require_idle()?;
        let index=self.views.iter().position(|v|v.lease.identity()==id).ok_or(HostError::Invalid)?;
        if !self.views[index].bindings.entries().is_empty() {return Err(HostError::Denied.into());}
        self.failed=true;
        // SAFETY: no binding remains and every prior unmap was invalidated.
        unsafe {self.context.release_va(&self.views[index].lease)?;}
        self.views.swap_remove(index);self.failed=false;Ok(())
    }
    /// Caller has released all command references that could be submitted later.
    pub(super) unsafe fn free_memory(&mut self,id:u64,ledger:&mut Ledger)->Result<(),Error> {
        self.require_idle()?;
        if self.views.iter().any(|v|v.bindings.references(id)) {return Err(HostError::Denied.into());}
        let index=self.memory.iter().position(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        ledger.unpin(Key::Bo(id))?;
        self.failed=true;
        let memory=&self.memory[index];
        // SAFETY: drained queue and backing retained through unmap/invalidation.
        unsafe {self.context.set_ram_binding(&memory.lease,0,&memory.buffer,0,memory.lease.bytes(),0,false)?;}
        self.invalidate_vm()?;
        // SAFETY: no translations or in-flight references remain.
        unsafe {self.context.release_va(&self.memory[index].lease)?;}
        let memory=self.memory.swap_remove(index);
        // SAFETY: the caller also excludes future resubmission of stale commands.
        unsafe {drop(memory.buffer.reclaim_quiesced());}
        self.failed=false;Ok(())
    }
    pub(super) fn root(&self)->u64 {self.context.root()}
    pub(super) fn methods(&self)->u64 {self.methods.address().get()}
    pub(super) fn promotion(&self,client:u32,channel:u32)->Result<[u8;560],Error> {self.context.promotion(client,channel)}
    /// Called once after the firmware owner creates and enables this channel.
    pub(super) fn activate_compute(&mut self,class_engine:u32)->Result<(),Error> {
        if self.class!=gr::Class::Graphics || self.serial!=0 || self.token.is_some() || self.compute_engine.is_some()
            || class_engine!=gr::Class::Compute.id() {return Err(HostError::Invalid.into());}
        self.compute_engine=Some(class_engine);Ok(())
    }
    pub(super) fn activate_copy(&mut self,class_engine:u32)->Result<(),Error> {
        if self.class!=gr::Class::Graphics || self.serial!=0 || self.token.is_some() || self.copy_engine.is_some() {return Err(HostError::Invalid.into());}
        ce::release(class_engine,4,Self::FENCE+8,1).map_err(|_|HostError::Invalid)?;
        self.copy_engine=Some(class_engine);Ok(())
    }
    pub(super) fn activate(&mut self,class_engine:u32,token:u32)->Result<(),Error> {
        if self.token.is_some() || self.failed {return Err(HostError::Invalid.into());}
        gr::release(self.class,class_engine,Self::FENCE,1).map_err(|_|HostError::Invalid)?;
        self.class_engine=class_engine;self.token=Some(token);Ok(())
    }
    pub(super) fn enable_completion_wake(&mut self)->Result<(),Error> {
        if self.class!=gr::Class::Graphics || self.serial!=0 || self.pending_len!=0 || self.failed || self.wake_completion {return Err(HostError::Invalid.into());}
        self.wake_completion=true;Ok(())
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
        self.begin_stream(&pushes,None)
    }

    pub(super) fn verify_probe(&self,completed:usize)->Result<(),Error> {
        self.require_idle()?;
        self.compute.as_ref().ok_or(HostError::Invalid)?.verify(completed)
    }

    pub(super) fn rebind_probe(&mut self)->Result<(),Error> {
        if self.failed || self.pending_len!=0 || self.external_busy || self.serial==0 {return Err(HostError::Denied.into());}
        let (va,old,new)=self.compute.as_mut().ok_or(HostError::Invalid)?.replacement()?;
        self.failed=true;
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
        self.failed=false;Ok(())
    }

    pub(super) fn recycle_probe_alias(&mut self)->Result<(),Error> {
        self.require_idle()?;
        self.failed=true;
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
        self.failed=false;Ok(())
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
    /// Validate every resident command range before publishing any descriptor.
    pub(super) fn begin_owned_stream(&mut self,pushes:&[gr::Push],ledger:&Ledger)->Result<(),Error> {
        self.validate_owned_stream(pushes,ledger)?;
        self.begin_stream(pushes,Some(ledger))
    }
    pub(super) fn begin_external_stream(&mut self,pushes:&[gr::Push],ledger:&Ledger)->Result<(),Error> {
        self.require_idle()?;
        if !pushes.is_empty() {self.validate_owned_stream(pushes,ledger)?;}
        self.external_busy=true;Ok(())
    }
    /// Release only after the external engine fence AND its FIFO drain.
    pub(super) fn end_external_stream(&mut self) {self.external_busy=false;}
    fn validate_owned_stream(&self,pushes:&[gr::Push],ledger:&Ledger)->Result<(),Error> {
        if pushes.is_empty() || pushes.len()>510 {return Err(HostError::Invalid.into());}
        for push in pushes {
            let bytes=u64::from(push.bytes);
            if bytes==0 || (push.address|bytes)&3!=0 {return Err(HostError::Invalid.into());}
            let inside=|base,size|push.address.checked_sub(base).and_then(|offset|offset.checked_add(bytes)).is_some_and(|end|end<=size);
            if self.memory.iter().any(|m|inside(m.lease.address(),m.lease.bytes())) {continue;}
            // A displayed image cannot be command storage, including via an alias.
            let displayed=|m:&Vram|ledger.displayed(Key::Bo(m.lease.identity())) || ledger.displayed(Key::Pitch(m.physical));
            if let Some(m)=self.vram.iter().find(|m|inside(m.lease.address(),m.bytes)) {
                if displayed(m) {return Err(HostError::Denied.into());}
                continue;
            }
            let view=self.views.iter().find(|v|v.kind==0 && push.address.checked_sub(v.lease.address())
                .is_some_and(|offset|v.bindings.covers(offset,bytes))).ok_or(HostError::Invalid)?;
            let offset=push.address-view.lease.address();
            if view.bindings.entries().iter().any(|b|b.offset<offset+bytes && b.offset+b.bytes>offset &&
                self.vram.iter().any(|m|m.lease.identity()==b.memory && displayed(m))) {
                return Err(HostError::Denied.into());
            }
        }
        Ok(())
    }
    pub(super) fn begin_memory(&mut self,id:u64,offset:usize,bytes:usize,ledger:&Ledger)->Result<(),Error> {
        // Synchronous initializer/scrub callers expect this submission alone.
        if self.pending_len!=0 {return Err(HostError::Denied.into());}
        let memory=self.memory.iter().find(|m|m.lease.identity()==id).ok_or(HostError::Invalid)?;
        if bytes==0 || (offset|bytes)&3!=0 || offset.checked_add(bytes).is_none_or(|end|end>memory.buffer.len()) {
            return Err(HostError::Invalid.into());
        }
        let bytes=u32::try_from(bytes).map_err(|_|HostError::Invalid)?;
        let push=gr::Push {address:memory.lease.address()+offset as u64,bytes,incomplete:false,no_prefetch:false};
        memory.buffer.before_doorbell();self.begin_stream(&[push],Some(ledger))
    }
    /// Caller provides commands backed by allocations retained by this owner.
    /// Initialization is completed before accepting external command streams.
    fn begin_stream(&mut self,pushes:&[gr::Push],ledger:Option<&Ledger>)->Result<(),Error> {
        if self.serial==0 {return Err(HostError::Invalid.into());}
        self.begin(pushes,ledger)
    }
    /// Capacity is checked under the same serialized owner as begin. False is
    /// recoverable busy: no bytes, references, serial or poison state change.
    pub(super) fn can_begin(&self,push_count:usize)->Result<bool,Error> {
        if self.failed {return Err(HostError::Denied.into());}
        if push_count>510 || self.issued==u32::MAX {return Err(HostError::Invalid.into());}
        // PFIFO acquires in completion_wake join all engines before the next
        // submission. Without that gate preserve the single-flight contract.
        if self.external_busy || self.pending_len==self.pending.len() ||
            (self.pending_len!=0 && (self.class!=gr::Class::Graphics || !self.wake_completion)) {return Ok(false);}
        gr::fifo_capacity(self.produced,self.retired,push_count+1).map_err(|_|HostError::Invalid.into())
    }
    pub(super) fn attach_vm(&self,ledger:&Ledger,batch:&channel::Batch)->Result<(),Error> {
        ledger.attach_vm(batch,|physical|self.vram.iter().any(|m|m.physical==physical))
    }
    fn quarantine(&self) {
        if let Some(epoch)=self.epoch {channel::fault(epoch,channel::GR);}
    }
    fn begin(&mut self,pushes:&[gr::Push],ledger:Option<&Ledger>)->Result<(),Error> {
        if ledger.map(|l|l.epoch)!=self.epoch {return Err(HostError::Invalid.into());}
        let result=self.publish(pushes,ledger);
        if result.is_err() && self.failed {self.quarantine();}
        result
    }
    fn publish(&mut self,pushes:&[gr::Push],ledger:Option<&Ledger>)->Result<(),Error> {
        if !self.can_begin(pushes.len())? {return Err(HostError::Denied.into());}
        let slot=(self.pending_head+self.pending_len)%self.pending.len();
        let command_base=slot*Self::COMPLETION_STRIDE;
        let fence=Self::FENCE+(slot*Self::FENCE_STRIDE) as u64;
        let token=self.token.ok_or(HostError::Invalid)?;
        let serial=self.issued.checked_add(1).ok_or(HostError::Invalid)?;
        let compute;let graphics;
        let mut combined=[0u32;42];
        let words=match self.class {
            gr::Class::Compute=>{
                compute=gr::compute_batch(self.class_engine,if self.issued==0 {Some(self.windows)}else{None},
                    None,fence,serial).map_err(|_|HostError::Invalid)?;
                compute.words()
            },
            gr::Class::Graphics=>{
                graphics=gr::release(self.class,self.class_engine,fence,serial).map_err(|_|HostError::Invalid)?;
                let mut length=0;
                if let Some(engine)=self.copy_engine {
                    combined[..8].copy_from_slice(&ce::release(engine,4,fence+8,serial).map_err(|_|HostError::Invalid)?);length=8;
                }
                if let Some(engine)=self.compute_engine {
                    let release=gr::release(gr::Class::Compute,engine,fence+4,serial).map_err(|_|HostError::Invalid)?;
                    combined[length..length+8].copy_from_slice(release.words());length+=8;
                }
                combined[length..length+7].copy_from_slice(graphics.words());length+=7;
                if self.wake_completion {
                    let wake=gr::completion_wake(fence,serial,self.compute_engine.is_some(),self.copy_engine.is_some()).map_err(|_|HostError::Invalid)?;
                    combined[length..length+wake.words().len()].copy_from_slice(wake.words());length+=wake.words().len();
                }
                &combined[..length]
            },
        };
        let completion=gr::Push {address:ce::PUSH+command_base as u64,bytes:(words.len()*4) as u32,incomplete:false,no_prefetch:false};
        // Reuse descriptor scratch storage; submission never allocates it.
        let count=pushes.len()+1;
        let next=gr::fifo_batch(pushes,completion,self.put,&mut self.entries[..count]).map_err(|_|HostError::Invalid)?;
        let end=self.produced.checked_add(count as u64).ok_or(HostError::Invalid)?;
        let mut batch=if let Some(ledger)=ledger {
            let batch=ledger.reserve(channel::GR,self.put,count,serial,command_base,words.len()*4)?;
            if batch.next!=next {return Err(HostError::Invalid.into());}
            if !pushes.is_empty() {self.attach_vm(ledger,&batch)?;}
            Some(batch)
        }else{None};
        self.failed=true;
        // A new observation may pass several queued boundaries. Reject GET
        // outside our live interval; never require it to equal producer PUT.
        gr::fifo_passed(self.produced,self.retired,self.retired,self.userd(0x88,None)?)
            .map_err(|_|HostError::Invalid)?;
        // Never clear a retired slot's fence. Its older value cannot satisfy
        // the new serial. Keeping it intact also lets a prefetched previous
        // completion_wake acquire finish; the new GPU release occurs only
        // after that acquire has allowed the FIFO to issue this submission.
        let slices=core::iter::once((command_base,words)).chain(self.entries[..count].iter().enumerate().map(|(i,entry)|
            (Self::FIFO_OFFSET+((self.put as usize+i)%512)*8,&entry[..])));
        for (base,values) in slices {
            for (i,&word) in values.iter().enumerate() {
                // SAFETY: distinct completion slot and reserved free FIFO range.
                // No new descriptor has been published while writing this slot.
                unsafe {self.commands.write_u16(base+i*4,word as u16).map_err(|_|HostError::Denied)?;
                    self.commands.write_u16(base+i*4+2,(word>>16) as u16).map_err(|_|HostError::Denied)?;}
            }
        }
        self.commands.before_doorbell();
        if let Some(b)=&mut batch {b.commit()?;}
        if self.userd(0x8c,Some(next))?!=next {return Err(HostError::Mapping.into());}
        let mut doorbell=self.device.bar_window(0,0xbb0000,4096)?;doorbell.write32(0x90,token)?;drop(doorbell);
        self.pending[slot]=Some(Pending {next,end,serial,fenced:false,
            completion:ce::ValueCompletion::new(serial,self.host.now_ns(),2_000_000_000,10_000_000)});
        self.pending_len+=1;self.produced=end;self.put=next;self.issued=serial;
        if let Some(b)=batch {b.published();}
        self.failed=false;Ok(())
    }
    pub(super) fn poll(&mut self)->Result<bool,Error> {
        if self.failed {return Err(HostError::Denied.into());}
        let slot=self.pending_head;
        let Some(mut pending)=self.pending[slot].take() else {return Err(HostError::Invalid.into());};
        self.failed=true;
        let result=(|| {
            if !self.observe_engine(slot,&mut pending)? {return Ok(false);}
            let get=self.userd(0x88,None)?;
            let passed=gr::fifo_passed(self.produced,self.retired,pending.end,get).map_err(|_|HostError::Invalid)?;
            let drained=pending.completion.poll(u32::from(passed),self.host.now_ns()).map_err(|source|Error::GrQueue {class:self.class.id(),serial:pending.serial,draining:true,value:get,fences:[pending.serial;3],get,next:pending.next,source})?;
            if drained && let Some(epoch)=self.epoch {channel::complete(epoch,channel::GR,pending.serial,get)?;}
            Ok(drained)
        })();
        match result {
            Ok(true)=>{
                self.retired=pending.end;self.serial=pending.serial;
                self.pending_head=(slot+1)%self.pending.len();self.pending_len-=1;
                self.failed=false;Ok(true)
            },
            other=>{
                // Both incomplete and failed receipts retain their command slot.
                // Failure remains quarantined until requester reset.
                self.pending[slot]=Some(pending);
                if other.is_ok() {self.failed=false;}else{self.quarantine();}
                other
            },
        }
    }
    // This observes fences only. Pending storage and FIFO accounting remain owned
    // by poll(), including the independent FIFO-drain timeout.
    fn observe_engine(&mut self,slot:usize,pending:&mut Pending)->Result<bool,Error> {
        if !pending.fenced {
            let base=Self::FENCE_OFFSET+slot*Self::FENCE_STRIDE;
            let fences=[super::read_display_notifier(&self.commands,base)?,super::read_display_notifier(&self.commands,base+4)?,super::read_display_notifier(&self.commands,base+8)?];
            let mut value=fences[0];
            // GR and compute can complete independently. A drained FIFO or a
            // graphics release alone does not release compute-owned buffers.
            if self.compute_engine.is_some() && fences[1]!=pending.serial {value=0;}
            if self.copy_engine.is_some() && fences[2]!=pending.serial {value=0;}
            let now=self.host.now_ns();
            if !pending.completion.poll(value,now).map_err(|source|Error::GrQueue {class:self.class.id(),serial:pending.serial,draining:false,value,fences,get:self.userd(0x88,None).unwrap_or(u32::MAX),next:pending.next,source})? {
                return Ok(false);
            }
            pending.fenced=true;
            pending.completion=ce::ValueCompletion::new(1,now,2_000_000_000,10_000_000);
        }
        Ok(true)
    }
    /// Engine readiness never authorizes freeing command storage or VM mutation.
    pub(super) fn poll_engine_serial(&mut self,serial:u32)->Result<bool,Error> {
        let result=self.observe_serial(serial);
        if result.is_err() && self.failed {self.quarantine();}
        result
    }
    fn observe_serial(&mut self,serial:u32)->Result<bool,Error> {
        if self.failed {return Err(HostError::Denied.into());}
        if serial==0 || serial>self.issued {return Err(HostError::Invalid.into());}
        if serial<=self.engine_serial.max(self.serial) {return Ok(true);}
        for offset in 0..self.pending_len {
            let slot=(self.pending_head+offset)%self.pending.len();
            let Some(mut pending)=self.pending[slot].take() else {self.failed=true;return Err(HostError::Invalid.into());};
            self.failed=true;
            let result=self.observe_engine(slot,&mut pending);
            let observed=pending.serial;
            // Keep even failed records quarantined until final reset.
            self.pending[slot]=Some(pending);
            match result {
                Err(error)=>return Err(error),
                Ok(false)=>{self.failed=false;return Ok(false);},
                Ok(true)=>{self.engine_serial=self.engine_serial.max(observed);self.failed=false;},
            }
            if self.engine_serial>=serial {return Ok(true);}
        }
        self.failed=true;Err(HostError::Invalid.into())
    }
    pub(super) fn pending_serial(&self)->Option<u32> {(self.pending_len!=0).then_some(self.issued)}
    /// Stable completion receipt. A completed serial remains observable; a
    /// future/unissued serial never causes a poll of another submission.
    pub(super) fn poll_serial(&mut self,serial:u32)->Result<bool,Error> {
        if self.failed {return Err(HostError::Denied.into());}
        if serial==0 {return Err(HostError::Invalid.into());}
        if serial<=self.serial {return Ok(true);}
        if serial>self.issued {return Err(HostError::Invalid.into());}
        // At most eight receipts, all checked in order. Return only the target's
        // stable completion, never just the result for some older batch.
        while self.serial<serial {
            if !self.poll()? {return Ok(false);}
        }
        Ok(true)
    }
    /// Observe the bounded engine prefix and retire only fully drained FIFO slots.
    pub(super) fn progress(&mut self)->Result<(u32,u32,u32),Error> {
        if self.failed {return Err(HostError::Denied.into());}
        if self.pending_len!=0 {let _=self.poll_engine_serial(self.issued)?;}
        for _ in 0..self.pending.len() {
            if self.pending_len==0 || !self.poll()? {break;}
        }
        Ok((self.issued,self.engine_serial.max(self.serial),self.serial))
    }
    pub(super) fn completed(&self)->u32 {self.serial}
    /// Caller has revoked every RM/firmware/channel reference by final reset.
    pub(super) unsafe fn reclaim_quiesced(self) {
        // SAFETY: caller proves quiescence for all allocations of this channel.

        if let Some(compute)=self.compute {unsafe {compute.reclaim_quiesced();}}
        // SAFETY: the same verified requester quiescence covers all resources.
        for memory in self.memory {unsafe {drop(memory.buffer.reclaim_quiesced());}}
        unsafe {self.context.reclaim_quiesced();drop(self.commands.reclaim_quiesced());drop(self.methods.reclaim_quiesced());}
    }
}
