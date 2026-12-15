//! GR ownership alongside retained scanout, with an independent external VM.
use super::*;
use aluminos_acpi::host::{Host,HostError};
use crate::nvidia_gsp_init as wire;
// Use the console owned by the active runtime; the retained driver is shared
// by browser, native applications and the standalone device qualification.
fn render_output(bytes:&[u8]) {
    if crate::application_runtime::services().is_some() {
        crate::application_runtime::output(bytes);
    } else {
        crate::boot_console::write_bytes(bytes);
    }
}
fn render_diagnostic(args:core::fmt::Arguments<'_>) {
    crate::application_runtime::diagnostic(args);
}


#[path="nvidia_scanout_pool.rs"]
mod scanout_pool;
#[path="nvidia_bar1.rs"]
mod cpu_vram;
pub(super) struct CpuVram {root:u64,pd0:u64,plan:crate::nvidia_bar1_plan::Plan,cpu:crate::pci_device::WcBar<'static>,physical:u64,handle:u32,published:usize,live:bool,space:crate::nvidia_gpu_va::Space,allocations:alloc::vec::Vec<CpuVramAllocation>}
struct CpuVramAllocation {id:u64,lease:crate::nvidia_gpu_va::Lease}
fn pool_error(error:scanout_pool::Error)->Error {
    (match error {scanout_pool::Error::Invalid=>HostError::Invalid,scanout_pool::Error::Busy=>HostError::Denied}).into()
}

fn publish_budget(heap: &crate::nvidia_gpu_vram::Arena) {
    let (managed_bytes, free_bytes) = heap.capacity();
    crate::VRAM_BUDGET.with(|budget| *budget = Some(aluminos_native_services::VramBudget { managed_bytes, free_bytes }));
}
pub(super) struct Render {pub channel:gr_channel::Channel,pub live:bool,pub info:wire::RenderInfo,pub(super) video:Option<super::video_channel::VideoQueue>,vram:alloc::vec::Vec<(u32,crate::nvidia_gpu_va::Lease)>,heap:crate::nvidia_gpu_vram::Arena,next_vram:u32,scratch_vram:alloc::vec::Vec<(u32,crate::nvidia_gpu_va::Lease)>,scanout:alloc::vec::Vec<ScanoutLease>,pools:alloc::vec::Vec<scanout_pool::Pool>,next_pool:u64,next_pool_lease:u64,scrub_commands:Option<u64>}
pub(super) struct RenderBacking {
    heap:crate::nvidia_gpu_vram::Arena,
    registrations:alloc::vec::Vec<(u32,crate::nvidia_gpu_va::Lease)>,
    next_handle:u32,
}
struct ScanoutLease {id:u64,output:usize,slot:usize,presented:bool,pending:bool}
pub(super) const VA:u32=0xc30090f1;
const MEMORY:u32=0xc3000040;
const GROUP:u32=0xc300a06c;
const CONTEXT:u32=0xc3009067;
const CHANNEL:u32=0xc300c56f;
const OBJECT:u32=0xc300c797;
const COMPUTE:u32=0xc300c7c0;
const COPY:u32=0xc300c7b5;

impl RetainedDisplay {
    pub(super) fn render_request(&mut self,request:[u8;4096])->Result<[u8;4096],Error> {
        if self.control.failed || self.control.pending.is_some() {return Err(HostError::Denied.into());}
        self.control.failed=true;
        let reply=queue_exchange(self.copy.device,self.copy.host,&mut self.control.queues,&mut self.control.tx,&mut self.control.rx,&request)?;
        check_rm_reply(&reply,&request)?;
        self.control.sequence=self.control.sequence.checked_add(1).ok_or(HostError::Invalid)?;
        self.control.failed=false;Ok(reply)
    }
    pub(super) fn render_control(&mut self,object:u32,command:u32,params:&[u8])->Result<alloc::vec::Vec<u8>,Error> {
        self.control.finish(self.copy.device,self.copy.host)?;
        self.control.failed=true;
        let result=queue_control(self.copy.device,self.copy.host,&mut self.control.queues,&mut self.control.tx,&mut self.control.rx,
            &mut self.control.sequence,self.control.client,object,command,params)?;
        self.control.failed=false;Ok(result)
    }
    /// Native device callbacks may allocate or touch bootstrap Host State but
    /// never call foreign code or schedule. Keep only this callback indivisible
    /// against another task on the device's admitted CPU; Mesa runs outside it.
    #[track_caller]
    pub(crate) fn render_mask(&self)->impl Drop+use<> {
        struct Mask {
            host:&'static crate::acpi_host::BootstrapHost,saved:Option<aluminos_acpi::host::InterruptState>,
            started:u64,
            caller:&'static core::panic::Location<'static>,
        }
        impl Drop for Mask {
            fn drop(&mut self) {
                let elapsed=self.host.now_ns().saturating_sub(self.started);
                if let Some(saved)=self.saved.take() {self.host.restore_interrupts(saved);}
                if elapsed>=2_000_000 {
                    render_diagnostic(format_args!("gpu-native-critical ns={elapsed} at={}:{}",self.caller.file(),self.caller.line()));
                }
            }
        }
        let host=self.copy.host;
        let saved=Some(host.disable_interrupts());
        Mask {host,saved,
            started:host.now_ns(),
            caller:core::panic::Location::caller(),
        }
    }
    pub fn create_render_queue(&mut self)->Result<(),Error> {
        if self.render.is_some() || self.render_bootstrap.is_some() || self.presentation.is_some() {return Err(HostError::Denied.into());}
        self.control.finish(self.copy.device,self.copy.host)?;
        let result=self.prepare_render();
        if result.is_err() {self.control.failed=true;}
        let render = result?;
        publish_budget(&render.heap);
        self.render=Some(render);
        Ok(())
    }
    fn prepare_render(&mut self)->Result<Render,Error> {
        let client=self.control.client;let device=self._rm_state.0;let subdevice=self.control.subdevice;
        macro_rules! alloc {($parent:expr,$handle:expr,$class:expr,$params:expr)=> {
            self.render_request(wire::rm_alloc(self.control.sequence,client,$parent,$handle,$class,$params).map_err(Error::GspInit)?)?
        };}
        let name=self.render_control(subdevice,0x20800110,&[0;68])?;
        let topology=self.render_control(subdevice,0x20801228,&wire::render_info_request())?;
        let gpcs=self.render_control(subdevice,0x2080122a,&[0;24])?;
        let gpc_mask=wire::render_gpc_mask(&gpcs).map_err(Error::GspInit)?;
        let mut tpc_masks=[0u32;32];
        for (gpc,mask) in tpc_masks.iter_mut().enumerate() {
            if gpc_mask&(1<<gpc)==0 {continue;}
            let mut params=[0;24];params[16..20].copy_from_slice(&(gpc as u32).to_le_bytes());
            let reply=self.render_control(subdevice,0x2080122b,&params)?;
            *mask=wire::render_tpc_mask(gpc as u32,&reply).map_err(Error::GspInit)?;
        }
        let heap=crate::nvidia_gpu_vram::Arena::new(self._vram.take_remaining()).map_err(|_|HostError::NoMemory)?;
        self.render_bootstrap=Some(RenderBacking {heap,registrations:alloc::vec::Vec::new(),next_handle:0xc7000000});
        let mut render_info=wire::render_info(&name,&topology,gpc_mask,&tpc_masks).map_err(Error::GspInit)?;
        render_info.memory=self.render_memory_info()?;
        let compression=self.render_control(subdevice,wire::MEMSYS_STATIC_CONFIG_COMMAND,&[0;wire::MEMSYS_STATIC_CONFIG_BYTES])?;
        render_info.compression=wire::render_compression(&compression).map_err(Error::GspInit)?;
        let c=render_info.compression;
        render_output(alloc::format!("AluminOS: GPU memory-system mode={} flags={:#x} compression-page={} shift={} ltc={} lts={} l2={} ram={} compression-policy=queried\n",
            c.mode,c.flags,c.page_size,c.page_shift,c.ltc_count,c.lts_per_ltc,c.l2_cache_bytes,c.ram_type).as_bytes());
        self.prepare_cpu_vram()?;
        render_info.native_heap=self.render_bootstrap.as_ref().unwrap().heap.capacity().0;
        let classes=self.render_control(device,0x800292,&[0;804])?;
        let address=self.copy.device.address();
        render_info.identity=wire::render_identity(self.shutdown.boot0,
            self.copy.device.config_read(0,aluminos_acpi::host::Width::U32)?,
            self.copy.device.config_read(8,aluminos_acpi::host::Width::U32)?&255,
            [u32::from(address.segment),u32::from(address.bus),u32::from(address.device()),u32::from(address.function())],
            &classes).map_err(Error::GspInit)?;
        if !wire::class_supported(&classes,0xc797).map_err(Error::GspInit)? {return Err(HostError::Invalid.into());}
        let partners=self.render_control(subdevice,0x20800147,&wire::gr_copy_partner_request(0xc56f))?;
        let copy_partner=wire::gr_copy_partner(0xc56f,&partners).map_err(Error::GspInit)?.ok_or(HostError::Unsupported)?;
        let mut va=[0u8;56];va[4..8].copy_from_slice(&8u32.to_le_bytes());
        va[8..16].copy_from_slice(&crate::nvidia_gpu_vm::VA_LIMIT.to_le_bytes());va[32..36].copy_from_slice(&65536u32.to_le_bytes());
        alloc!(device,VA,0x90f1,&va);
        let mut memory=[0u8;128];memory[..4].copy_from_slice(&0x414c554du32.to_le_bytes());
        memory[8..12].copy_from_slice(&0x100u32.to_le_bytes());memory[24..28].copy_from_slice(&0x10000000u32.to_le_bytes());
        memory[28..32].copy_from_slice(&4u32.to_le_bytes());memory[64..72].copy_from_slice(&65536u64.to_le_bytes());memory[72..80].copy_from_slice(&65536u64.to_le_bytes());
        let reply=alloc!(device,MEMORY,0x40,&memory);
        let payload=wire::rm_response(&reply,103,self.control.sequence-1).map_err(Error::GspInit)?.payload;
        if payload.len()!=160 {return Err(HostError::Invalid.into());}
        let (instance,_)=wire::vram_extent(&payload[32..],self.shutdown.non_wpr,65536).map_err(Error::GspInit)?;
        clear_instance_backing(self.copy.device,instance)?;
        let methods=self.render_control(subdevice,0x20802a08,&[0;4])?;
        let method_bytes=u32::from_le_bytes(methods[..4].try_into().unwrap()) as usize;
        let mut info=self.render_control(subdevice,0x20800a33,&[0;1664])?;
        let pdb=self.render_control(subdevice,0x20800a47,&[0;8])?;
        let mut query=[0u8;528];query[..4].copy_from_slice(&1u32.to_le_bytes());query[4..8].copy_from_slice(&0x2cu32.to_le_bytes());
        let count=self.render_control(subdevice,0x20801228,&query)?;
        if count[..8]!=query[..8] {return Err(HostError::Invalid.into());}
        crate::nvidia_gr::include_subcontext_headers(&mut info,&pdb,u32::from_le_bytes(count[8..12].try_into().unwrap()),0).map_err(|_|HostError::Invalid)?;
        let layout=crate::nvidia_gr::context_layout(&info,0,1<<32,1<<38).map_err(|_|HostError::Invalid)?;
        let mut scratch=alloc::vec::Vec::new();
        scratch.try_reserve(4).map_err(|_|HostError::NoMemory)?;
        for region in layout.iter().flatten().filter(|r|(3..=6).contains(&r.id)) {
            let backing=self.render_bootstrap.as_mut().unwrap();
            backing.registrations.try_reserve(1).map_err(|_|HostError::NoMemory)?;
            let handle=backing.next_handle;
            if handle>=0xc8000000 {return Err(HostError::NoMemory.into());}
            let lease=backing.heap.allocate(region.requirement.allocation,region.requirement.alignment).map_err(|_|HostError::NoMemory)?;
            let physical=lease.address();let bytes=lease.bytes();
            backing.next_handle+=1;
            backing.registrations.push((handle,lease)); // ownership precedes RPC
            self.render_request(wire::rm_scanout_memory(self.control.sequence,client,device,handle,physical,bytes).map_err(Error::GspInit)?)?;
            // The registration and lease remain owned on every failure. Retire
            // CE's SYS fence and FIFO before GR can acquire this scratch.
            let lease=&self.render_bootstrap.as_ref().unwrap().registrations.last().ok_or(HostError::Internal)?.1;
            self.copy.clear_owned_physical(lease,self.shutdown.non_wpr)?;
            scratch.push((region.id,physical,bytes));
        }
        let mut channel=gr_channel::Channel::prepare_with_scratch(self.copy.device,self.copy.host,self.shutdown.domain,self.shutdown.frames,
            &info,method_bytes,instance,crate::nvidia_gr::Class::Graphics,&scratch,false,Some(self.copy.ledger.epoch))?;
        bind_external_root(self.copy.device,self.copy.host,&mut self.control.queues,&mut self.control.tx,&mut self.control.rx,
            &mut self.control.sequence,client,device,VA,channel.root())?;
        let mut params=[0u8;28];params[8..12].copy_from_slice(&VA.to_le_bytes());params[12..16].copy_from_slice(&wire::ChannelEngine::Graphics.rm_type().to_le_bytes());
        alloc!(device,GROUP,0xa06c,&params);
        let mut params=[0u8;12];params[..4].copy_from_slice(&VA.to_le_bytes());alloc!(GROUP,CONTEXT,0x9067,&params);
        self.render_request(wire::rm_engine_channel(self.control.sequence,client,GROUP,CHANNEL,CONTEXT,wire::ChannelEngine::Graphics,
            instance,instance+4096,channel.methods(),method_bytes).map_err(Error::GspInit)?)?;
        self.render_control(subdevice,0x2080012b,&channel.promotion(client,CHANNEL)?)?;
        let mut params=[0u8;16];params[..4].copy_from_slice(&2u32.to_le_bytes());params[8..12].copy_from_slice(&16u32.to_le_bytes());
        alloc!(CHANNEL,OBJECT,0xc797,&params);
        if render_info.identity.classes[4]!=crate::nvidia_gr::Class::Compute.id() {return Err(HostError::Invalid.into());}
        alloc!(CHANNEL,COMPUTE,render_info.identity.classes[4],&params);
        let mut compute_query=[0;16];compute_query[..4].copy_from_slice(&COMPUTE.to_le_bytes());
        let compute=self.render_control(CHANNEL,0x906f0101,&compute_query)?;
        if u32::from_le_bytes(compute[8..12].try_into().unwrap())!=render_info.identity.classes[4] {return Err(HostError::Invalid.into());}
        channel.activate_compute(u32::from_le_bytes(compute[4..8].try_into().unwrap()))?;
        if render_info.identity.classes[0]!=0xc7b5 {return Err(HostError::Unsupported.into());}
        let mut copy_params=[0;8];copy_params[..4].copy_from_slice(&1u32.to_le_bytes());copy_params[4..].copy_from_slice(&copy_partner.to_le_bytes());
        alloc!(CHANNEL,COPY,render_info.identity.classes[0],&copy_params);
        let mut copy_query=[0;16];copy_query[..4].copy_from_slice(&COPY.to_le_bytes());
        let copy=self.render_control(CHANNEL,0x906f0101,&copy_query)?;
        if u32::from_le_bytes(copy[8..12].try_into().unwrap())!=render_info.identity.classes[0] {return Err(HostError::Invalid.into());}
        channel.activate_copy(u32::from_le_bytes(copy[4..8].try_into().unwrap()))?;
        let token=self.render_control(CHANNEL,0xc36f0108,&[0;4])?;
        params.fill(0);params[..4].copy_from_slice(&OBJECT.to_le_bytes());
        let object=self.render_control(CHANNEL,0x906f0101,&params)?;
        if u32::from_le_bytes(object[8..12].try_into().unwrap())!=0xc797 {return Err(HostError::Invalid.into());}
        channel.activate(u32::from_le_bytes(object[4..8].try_into().unwrap()),u32::from_le_bytes(token[..4].try_into().unwrap()))?;
        let interrupts=self.render_control(subdevice,0x20800a5c,&[0;2112])?;
        // Ampere RAMFC routes PBDMA NON_STALL_INTERRUPT to the runlist
        // engine's notification vector (NVIDIA kfifoInitRamfcIntrNotify_GA100).
        let vector=wire::notification_vector(&interrupts,84).map_err(Error::GspInit)?;
        self.copy.irq.enable_render(self.copy.device,vector)?;
        channel.enable_completion_wake()?;
        self.render_control(GROUP,0xa06c0101,&[1,0,0])?;
        let RenderBacking {heap,registrations,next_handle}=self.render_bootstrap.take().unwrap();
        Ok(Render {channel,live:true,info:render_info,video:None,vram:alloc::vec::Vec::new(),heap,next_vram:next_handle,scratch_vram:registrations,scanout:alloc::vec::Vec::new(),pools:alloc::vec::Vec::new(),next_pool:1,next_pool_lease:1,scrub_commands:None})
    }
    pub fn render_info(&self)->Result<wire::RenderInfo,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        Ok(self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.info)
    }
    pub fn render_sysmem_capacity(&self)->Result<(u64,u64),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        Ok(self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.memory_budget())
    }

    pub fn render_residency(&self)->Result<(usize,usize,usize,u64,u64),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        Ok(self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.residency())
    }
    pub fn render_vram_capacity(&self)->Result<(u64,u64),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        Ok(self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.heap.capacity())
    }
    pub fn render_memory_info(&mut self)->Result<wire::RenderMemory,Error> {
        let reply=self.render_control(self.control.subdevice,0x20801303,&wire::render_memory_request())?;
        let result=wire::render_memory(&reply).map_err(Error::GspInit);

        if result.is_err() {render_output(alloc::format!("AluminOS: MESA invalid FB info: {:02x?}\n",&reply[..reply.len().min(36)]).as_bytes());}
        result
    }
    pub fn render_allocate_view(&mut self,bytes:u64,alignment:u64,kind:u8,fixed:Option<u64>)->Result<(u64,u64),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.allocate_view(bytes,alignment,kind,fixed)
    }
    /// Caller revokes concurrent/future references to the affected VA range.
    pub unsafe fn render_bind_view(&mut self,id:u64,offset:u64,bytes:u64,memory:Option<(u64,u64)>)->Result<(),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        unsafe {self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.bind_view(id,offset,bytes,memory)}
    }
    /// Caller revokes all references; any remaining binding prevents release.
    pub unsafe fn render_free_view(&mut self,id:u64)->Result<(),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        unsafe {self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.free_view(id)}
    }
    pub fn render_allocate_memory(&mut self,bytes:u64,alignment:u64)->Result<u64,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.allocate_memory(bytes,alignment,&mut self.copy.ledger)
    }
    pub fn render_allocate_vram(&mut self,bytes:u64,alignment:u64)->Result<(u64,u64),Error> {
        self.render_allocate_vram_sized(bytes,alignment,crate::nvidia_gpu_vm::LeafSize::Small4K)
    }
    /// Dedicated raw-compressed storage. Firmware policy and physical-region
    /// ownership are checked before allocating or registering anything.
    pub fn render_allocate_tiled_vram(&mut self,bytes:u64,alignment:u64,kind:u8,tile_mode:u16)->Result<(u64,u64),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        if !wire::compressed_layout(kind,tile_mode) {return Err(HostError::Unsupported.into());}
        let c=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.info.compression;
        if c.mode!=4 || c.flags&3!=0 || c.page_size!=65536 || c.page_shift!=16 {return Err(HostError::Unsupported.into());}
        let (id,va)=self.render_allocate_vram_backing(bytes,alignment,crate::nvidia_gpu_vm::LeafSize::Big64K,kind)?;
        let result=(|| {
            self.scrub_render_vram(id)?;
            // SAFETY: new private allocation has never been returned to a client.
            unsafe {self.render.as_mut().unwrap().channel.retag_vram(id,kind)?;}
            Ok((id,va))
        })();
        if result.is_err() {self.control.failed=true;}
        result
    }
    /// Scrub only the private plain alias. The command buffer is retained and
    /// reused by this serialized owner, never allocated per frame or exported.
    fn scrub_render_vram(&mut self,id:u64)->Result<(),Error> {
        let (va,bytes,kind)=self.render.as_ref().ok_or(HostError::Invalid)?.channel.vram_extent(id).ok_or(HostError::Invalid)?;
        if kind!=0 {return Err(HostError::Denied.into());}
        let commands=match self.render.as_ref().unwrap().scrub_commands {
            Some(id)=>id,
            None=>{
                let commands=self.render_allocate_memory(4096,4096)?;
                self.render.as_mut().unwrap().scrub_commands=Some(commands);commands
            },
        };
        let (_,cpu,_)=self.render_memory_map(commands)?;
        let mut offset=0;
        while offset<bytes {
            let chunk=(bytes-offset).min(crate::nvidia_ce::SCRUB_MAX_BYTES);
            let words=crate::nvidia_ce::scrub_virtual(0xc7b5,4,va+offset,chunk).map_err(|_|HostError::Invalid)?;
            for (i,word) in words.into_iter().enumerate() {unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}}
            // SYS release, every engine fence and FIFO retirement precede reuse.
            unsafe {self.render_submit_memory(commands,0,52)?;}
            offset+=chunk;
        }
        Ok(())
    }
    /// Ordinary allocations keep their original uncompressed mapping.
    pub(crate) fn render_allocate_vram_sized(&mut self,bytes:u64,alignment:u64,size:crate::nvidia_gpu_vm::LeafSize)->Result<(u64,u64),Error> {
        self.render_allocate_vram_backing(bytes,alignment,size,0)
    }
    fn render_allocate_vram_backing(&mut self,bytes:u64,alignment:u64,size:crate::nvidia_gpu_vm::LeafSize,kind:u8)->Result<(u64,u64),Error> {
        if bytes==0 || bytes&(size.bytes()-1)!=0 || alignment<size.bytes() || !alignment.is_power_of_two() {return Err(HostError::Invalid.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.require_idle()?;
        // Reserve headroom for the first compressed-allocation scrub command.
        self.copy.ledger.admit(1+usize::from(kind!=0 && render.scrub_commands.is_none()))?;
        // Synchronous RM allocation shares the queue with asynchronous display
        // demand. Retire that response before taking a sequence or heap lease.
        // This does not wait for another output to finish scanning out.
        self.control.finish(self.copy.device,self.copy.host)?;
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.vram.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let handle=render.next_vram;
        if handle>=0xc8000000 {return Err(HostError::NoMemory.into());}
        let lease=if kind==0 {render.heap.allocate(bytes,alignment)}else{render.heap.allocate_compression_capable(bytes,alignment)}.map_err(|_|HostError::NoMemory)?;
        publish_budget(&render.heap);
        let physical=lease.address();let allocation_bytes=lease.bytes();
        render.next_vram+=1;
        // c7 is reserved for render memory registrations. Retain physical
        // ownership before RPC, including uncertain or failed replies.
        render.vram.push((handle,lease));
        self.render_request(wire::rm_vram_memory(self.control.sequence,self.control.client,self._rm_state.0,
            handle,physical,allocation_bytes,kind).map_err(Error::GspInit)?)?;
        self.control.failed=true;
        // SAFETY: this owner retains the RM handle through every mapping and
        // quarantines it until reset if attach/invalidate fails.
        let result=unsafe {self.render.as_mut().unwrap().channel.attach_vram_sized(physical,bytes,alignment,handle,size)}?;
        self.copy.ledger.import(Key::Bo(result.0))?;
        self.control.failed=false;Ok(result)
    }
    pub(super) fn render_legacy_output_acquired(&self,index:usize)->bool {
        self.render.as_ref().is_some_and(|r|r.scanout.iter().any(|s|s.output==index) || r.pools.iter().any(|p|p.output==index))
    }
    pub(super) fn render_direct_allocation(&self,id:u64)->Result<(u64,u64),Error> {
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.require_idle()?;
        let handle=render.channel.vram_handle(id).ok_or(HostError::Invalid)?;
        if !render.vram.iter().any(|(h,_)|*h==handle) {return Err(HostError::Invalid.into());}
        let (_,bytes,kind)=render.channel.vram_extent(id).ok_or(HostError::Invalid)?;
        if kind!=0 {return Err(HostError::Invalid.into());}
        Ok((render.channel.vram_physical(id)?,bytes))
    }
    pub(super) fn render_scanout_acquired(&self)->bool {
        !self.direct_images.is_empty() || self.render.as_ref().is_some_and(|r|!r.scanout.is_empty() || !r.pools.is_empty())
    }
    pub fn render_output_count(&self)->usize {self.outputs.len()}
    pub fn render_scanout_surface(&self)->Result<crate::nvidia_display::Surface,Error> {self.render_output_surface(0)}
    pub fn render_output_surface(&self,index:usize)->Result<crate::nvidia_display::Surface,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        Ok(self.outputs.get(index).ok_or(HostError::Invalid)?.surface)
    }
    /// Mode retained from the acknowledged display configuration, not UI FPS.
    pub fn render_output_mode(&self,index:usize)->Result<(u32,u32,aluminos_display::edid::Timing),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let (display,head,raster)=self._rasters.get(index).ok_or(HostError::Invalid)?;
        Ok((*display,*head,raster.timing))
    }
    /// Import only the inactive, display-owned primary surface into the render
    /// VM. Its physical storage remains owned by the display through release,
    /// including after it becomes the active scanout. No CPU mapping exists.
    pub fn render_acquire_output(&mut self,index:usize)->Result<(u64,u64),Error> {
        if self.direct_images.iter().any(|image|image.output==index) {return Err(HostError::Denied.into());}
        if self.control.failed || self.presentation.is_some()
            || self.render.as_ref().is_some_and(|r|r.scanout.iter().any(|s|s.output==index) || r.pools.iter().any(|p|p.output==index)) {
            return Err(HostError::Denied.into());
        }
        let output=self.outputs.get(index).ok_or(HostError::Invalid)?;
        if output.failed || output.pending.is_some() {return Err(HostError::Denied.into());}
        let slot=output.current^1;
        let (physical,bytes)=output.extents[slot];let handle=output.memory_handles[slot];
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.require_idle()?;
        render.scanout.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        self.control.failed=true;
        // SAFETY: RetainedDisplay owns the RM registration and physical range;
        // failed publication quarantines it with the rest of the device.
        let (id,va)=unsafe {render.channel.acquire_scanout_mapping(physical,bytes,handle)}?;
        render.scanout.push(ScanoutLease {id,output:index,slot,presented:false,pending:false});
        self.control.failed=false;Ok((id,va))
    }
    /// Producer must complete all writes and exclude future GPU references to
    /// the acquired surface before calling. Completion retires the old display
    /// surface; retiring this import never frees display-owned storage.
    pub unsafe fn render_present_scanout(&mut self,id:u64)->Result<u64,Error> {
        // SAFETY: forward the completed producer and exclusion guarantee.
        unsafe {self.render_begin_scanout(id)?;}
        loop {
            if let Some(stamp)=self.render_poll_scanout(id)? {return Ok(stamp);}
            core::hint::spin_loop();
        }
    }
    /// Publish UPDATE after the caller's render completion. No extra GR NOP
    /// or wait for vertical blank: retirement is observed by poll_scanout.
    /// # Safety
    /// All producer writes are complete; no future references may write this
    /// scanout until a later acquisition retires its display ownership.
    pub unsafe fn render_begin_scanout(&mut self,id:u64)->Result<(),Error> {
        unsafe {self.render_begin_scanout_mode(id,crate::nvidia_display::PresentMode::Fifo)}
    }
    /// Same producer exclusion and retirement contract as render_begin_scanout.
    pub unsafe fn render_begin_scanout_mode(&mut self,id:u64,mode:crate::nvidia_display::PresentMode)->Result<(),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let lease=self.render.as_ref().filter(|r|r.live).and_then(|r|r.scanout.iter().find(|s|s.id==id)).ok_or(HostError::Invalid)?;
        if lease.id!=id || lease.presented {return Err(HostError::Invalid.into());}
        let slot=lease.slot;let index=lease.output;
        if self.outputs[index].current==slot || self.outputs[index].pending.is_some() || self.outputs[index].failed {
            return Err(HostError::Denied.into());
        }
        self.control.active(self.copy.device,self.copy.host)?;
        // Mark before publication; failed UPDATE cannot be retried or released.
        let lease=self.render.as_mut().unwrap().scanout.iter_mut().find(|s|s.id==id).unwrap();
        lease.presented=true;lease.pending=true;
        let result=self.with_output(index,|view|view.submit_flip_mode(slot,mode));
        if result.is_err() {self.control.failed=true;}
        result
    }
    /// One bounded hardware observation. None retains the lease and its GSP
    /// control interval. Only a completed notifier permits release/reacquisition.
    pub fn render_poll_scanout(&mut self,id:u64)->Result<Option<u64>,Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let lease=self.render.as_ref().filter(|r|r.live).and_then(|r|r.scanout.iter().find(|s|s.id==id)).ok_or(HostError::Invalid)?;
        if lease.id!=id || !lease.pending {return Err(HostError::Invalid.into());}
        let index=lease.output;
        let result=self.with_output(index,|view|Ok(view.poll_commit()?.then_some(view.stamp)));
        match result {
            Ok(Some(stamp))=>{
                // An acknowledged live performance lease already admitted this
                // flip. Observe renewal once; its reply must not stall display
                // retirement. New firmware RPCs and teardown still finish it.
                self.control.poll_finish(self.copy.device,self.copy.host)?;
                self.render.as_mut().unwrap().scanout.iter_mut().find(|s|s.id==id).unwrap().pending=false;
                Ok(Some(stamp))
            },
            Ok(None)=>Ok(None),
            Err(error)=>{self.control.failed=true;Err(error)},
        }
    }
    /// Claim one output exclusively. The returned count describes its actual
    /// retained extents, not a caller-selected or fabricated swapchain size.
    pub fn render_pool_open(&mut self,index:usize)->Result<(u64,u32),Error> {
        if self.direct_images.iter().any(|image|image.output==index) {return Err(HostError::Denied.into());}
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let output=self.outputs.get(index).ok_or(HostError::Invalid)?;
        if output.failed || output.pending.is_some() {return Err(HostError::Denied.into());}
        let count=u32::try_from(output.extents.len()).map_err(|_|HostError::Invalid)?;
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        if render.scanout.iter().any(|s|s.output==index) || render.pools.iter().any(|p|p.output==index) {
            return Err(HostError::Denied.into());
        }
        let token=render.next_pool;
        let next=token.checked_add(1).ok_or(HostError::Invalid)?;
        let pool=scanout_pool::Pool::new(token,index).map_err(pool_error)?;
        if pool.imports.len()!=count as usize {return Err(HostError::Unsupported.into());}
        render.pools.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        render.pools.push(pool);render.next_pool=next;Ok((token,count))
    }
    /// Stable addressability only, including the current slot. Importing does
    /// not grant permission to write: only a successful pool acquire does.
    /// Initial import and final import retirement require a drained GR channel.
    pub fn render_pool_import(&mut self,token:u64,slot:u32)->Result<(u64,u64,u64),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let p=render.pools.iter().position(|p|p.token==token).ok_or(HostError::Invalid)?;
        let pool=&render.pools[p];let slot=slot as usize;
        render.channel.require_idle()?;
        if slot>=pool.imports.len() || pool.imports[slot].is_some() || pool.lease.is_some() {return Err(HostError::Invalid.into());}
        let output=&self.outputs[pool.output];
        if output.failed || output.pending.is_some() {return Err(HostError::Denied.into());}
        let (physical,bytes)=output.extents[slot];let handle=output.memory_handles[slot];
        // Ownership is published before the potentially fallible VM operation;
        // an uncertain mapping result quarantines the whole retained device.
        self.control.failed=true;
        let render=self.render.as_mut().unwrap();
        let (id,address)=unsafe {render.channel.acquire_scanout_mapping(physical,bytes,handle)}?;
        render.pools[p].install(slot,scanout_pool::Import {id,address,bytes}).map_err(pool_error)?;
        self.control.failed=false;Ok((id,address,bytes))
    }
    /// None is recoverable busy and changes no ownership. The write grant is
    /// the lease token, separate from the persistent import's memory identity.
    /// Unrelated GR submissions may remain in flight on this retained device.
    pub fn render_pool_acquire(&mut self,token:u64)->Result<Option<(u64,u32)>,Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let p=render.pools.iter().position(|p|p.token==token).ok_or(HostError::Invalid)?;
        let output=&self.outputs[render.pools[p].output];
        if output.failed {return Err(HostError::Denied.into());}
        if output.pending.is_some() {return Ok(None);}
        let current=output.current;
        let render=self.render.as_mut().unwrap();
        let lease=render.next_pool_lease;
        let next=lease.checked_add(1).ok_or(HostError::Invalid)?;
        let Some(slot)=render.pools[p].acquire(current,lease).map_err(pool_error)? else {return Ok(None);};
        render.next_pool_lease=next;Ok(Some((lease,slot as u32)))
    }
    /// # Safety
    /// Every producer write to this checkout is complete. No future command
    /// may write this slot until a new acquire grants it after display retirement.
    pub unsafe fn render_pool_begin(&mut self,token:u64,mode:crate::nvidia_display::PresentMode)->Result<(),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let p=render.pools.iter().position(|p|p.lease.is_some_and(|l|l.token==token)).ok_or(HostError::Invalid)?;
        let pool=&render.pools[p];let lease=pool.lease.unwrap();let output=pool.output;
        if lease.pending {return Err(HostError::Invalid.into());}
        if self.outputs[output].failed || self.outputs[output].pending.is_some() || self.outputs[output].current==lease.slot {
            return Err(HostError::Denied.into());
        }
        self.control.active(self.copy.device,self.copy.host)?;
        // Consume checkout before UPDATE. Any uncertain submission stays
        // pending and cannot be canceled, freed, reacquired or retried.
        let slot=self.render.as_mut().unwrap().pools[p].begin(token).map_err(pool_error)?;
        let result=self.with_output(output,|view|view.submit_flip_mode(slot,mode));
        if result.is_err() {self.control.failed=true;}
        result
    }
    /// Retire the generation token only after the actual output notifier. A
    /// stale token cannot cancel, replay or poll a later checkout of this slot.
    pub fn render_pool_poll(&mut self,token:u64)->Result<Option<u64>,Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let p=render.pools.iter().position(|p|p.lease.is_some_and(|l|l.token==token && l.pending)).ok_or(HostError::Invalid)?;
        let output=render.pools[p].output;
        let result=(|| {
            let stamp=self.with_output(output,|view|->Result<Option<u64>,Error> {Ok(view.poll_commit()?.then_some(view.stamp))})?;
            if stamp.is_some() {
                self.control.poll_finish(self.copy.device,self.copy.host)?;
                self.render.as_mut().unwrap().pools[p].retire(token).map_err(pool_error)?;
            }
            Ok(stamp)
        })();
        if result.is_err() {self.control.failed=true;}
        result
    }
    /// Cancel only an unpublished checkout. Caller first revokes all producer
    /// references to its write grant; cancellation never cancels a display flip.
    pub fn render_pool_cancel(&mut self,token:u64)->Result<(),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        // A canceled write grant cannot outlive a still-executing producer.
        // This teardown path is conservative across unrelated GR submissions.
        render.channel.require_idle()?;
        let pool=render.pools.iter_mut().find(|p|p.lease.is_some_and(|l|l.token==token)).ok_or(HostError::Invalid)?;
        pool.cancel(token).map_err(pool_error)
    }
    /// Every import must first be retired through render_free_memory, which
    /// keeps display backing owned while revoking the render memory identity.
    pub fn render_pool_close(&mut self,token:u64)->Result<(),Error> {
        if self.control.failed || self.presentation.is_some() {return Err(HostError::Denied.into());}
        let render=self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let p=render.pools.iter().position(|p|p.token==token).ok_or(HostError::Invalid)?;
        render.pools[p].can_close().map_err(pool_error)?;
        let output=&self.outputs[render.pools[p].output];
        if output.failed || output.pending.is_some() {return Err(HostError::Denied.into());}
        self.render.as_mut().unwrap().pools.swap_remove(p);Ok(())
    }
    pub fn render_memory_map(&self,id:u64)->Result<(u64,*mut u8,usize),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.memory_map(id)
    }
    /// Caller revokes future command and CPU references before freeing memory.
    pub unsafe fn render_free_memory(&mut self,id:u64)->Result<(),Error> {
        if self.direct_images.iter().any(|image|image.memory==id) {return Err(HostError::Denied.into());}
        if self.control.failed {return Err(HostError::Denied.into());}
        if unsafe {self.free_cpu_vram(id)?} {return Ok(());}
        if let Some((pool,slot))=self.render.as_ref().and_then(|r|r.pools.iter().enumerate().find_map(|(p,pool)|
            pool.imports.iter().position(|i|i.is_some_and(|i|i.id==id)).map(|slot|(p,slot)))) {
            self.render.as_ref().unwrap().pools[pool].can_forget(slot,id).map_err(pool_error)?;
            // Caller has revoked every future command reference. The channel
            // enforces a drained VM before revoking this import's identity.
            unsafe {self.render.as_mut().unwrap().channel.retain_scanout_mapping(id)?;}
            self.render.as_mut().unwrap().pools[pool].imports[slot]=None;
            return Ok(());
        }
        if let Some(index)=self.render.as_ref().and_then(|r|r.scanout.iter().position(|s|s.id==id)) {
            if self.render.as_ref().unwrap().scanout[index].pending {return Err(HostError::Denied.into());}
            // Revoke this import's identity, retaining the display-owned
            // translation privately until reacquisition or render VM teardown.
            unsafe {self.render.as_mut().unwrap().channel.retain_scanout_mapping(id)?;}
            self.render.as_mut().unwrap().scanout.remove(index);return Ok(());
        }
        if let Some(handle)=self.render.as_ref().filter(|r|r.live).and_then(|r|r.channel.vram_handle(id)) {
            self.control.finish(self.copy.device,self.copy.host)?;
            if self.render.as_ref().unwrap().channel.vram_extent(id).is_some_and(|(_,_,kind)|kind!=0) {
                let result=(|| {
                    // SAFETY: caller revoked all references; queues are idle.
                    unsafe {self.render.as_mut().unwrap().channel.retag_vram(id,0)?;}
                    self.scrub_render_vram(id)
                })();
                if result.is_err() {self.control.failed=true;}
                result?;
            }
            unsafe {self.render.as_mut().unwrap().channel.detach_vram(id,&mut self.copy.ledger)?;}
            self.render_request(wire::rm_free(self.control.sequence,self.control.client,self._rm_state.0,handle).map_err(Error::GspInit)?)?;
            let render=self.render.as_mut().unwrap();
            let index=render.vram.iter().position(|(h,_)|*h==handle).ok_or(HostError::Invalid)?;
            let (_,lease)=render.vram.swap_remove(index);
            render.heap.release(&lease).map_err(|_|HostError::Invalid)?;
            publish_budget(&render.heap);return Ok(());
        }
        // SAFETY: pass the caller's lifetime guarantee to the retained channel.
        unsafe {self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.free_memory(id,&mut self.copy.ledger)}
    }
    pub fn render_begin_completion(&mut self)->Result<u32,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.begin_completion(Some(&self.copy.ledger))?;
        render.channel.pending_serial().ok_or(HostError::Invalid.into())
    }
    pub fn render_completion(&mut self)->Result<u32,Error> {
        let serial=self.render_begin_completion()?;
        while !self.render_poll_commands(serial)? {core::hint::spin_loop();}
        Ok(serial)
    }
    /// Trusted compiler command stream in an owned allocation. Host writes must
    /// finish before entry and cannot resume until this completion returns.
    pub unsafe fn render_submit_memory(&mut self,id:u64,offset:usize,bytes:usize)->Result<u32,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.begin_memory(id,offset,bytes,&self.copy.ledger)?;
        while !render.channel.poll()? {core::hint::spin_loop();}
        Ok(render.channel.completed())
    }
    /// Trusted resident command ranges. All backing remains owned by this VM;
    /// the caller must not mutate command bytes until completion returns.
    pub unsafe fn render_submit_commands(&mut self,pushes:&[crate::nvidia_gr::Push])->Result<u32,Error> {
        // SAFETY: retain the caller's immutable commands until completion.
        let serial=unsafe {self.render_begin_commands(pushes)?};
        while !self.render_poll_commands(serial)? {core::hint::spin_loop();}
        Ok(serial)
    }
    /// Submit one retained command batch without waiting for engine fences or
    /// FIFO drain. Until poll returns true the caller must retain all referenced
    /// resources and exclude CPU/GPU writes to its command bytes. On error after
    /// publication, backing remains quarantined until device reset.
    pub fn render_commands_capacity(&self,count:usize)->Result<bool,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.can_begin(count)
    }
    pub unsafe fn render_begin_commands(&mut self,pushes:&[crate::nvidia_gr::Push])->Result<u32,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        render.channel.begin_owned_stream(pushes,&self.copy.ledger)?;
        render.channel.pending_serial().ok_or(HostError::Invalid.into())
    }
    /// One observation of all participating engine fences plus FIFO drain.
    /// Already completed receipts can be queried by several dependent fences.
    pub fn render_poll_commands(&mut self,serial:u32)->Result<bool,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        // Clear before observing completion: a later hardware notification
        // remains pending and can wake the owner after this bounded poll.
        self.copy.irq.acknowledge_render(self.copy.device)?;
        let result=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.poll_serial(serial);
        if let Err(ref err) = result && !matches!(err, Error::Host(HostError::Invalid)) {
            self.report_engine_fault(err);
        }
        result
    }
    pub fn render_progress(&mut self)->Result<(u32,u32,u32),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        self.copy.irq.acknowledge_render(self.copy.device)?;
        let result=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.progress();
        if let Err(ref err)=result {self.report_engine_fault(err);}
        result
    }
    pub fn render_poll_engine_commands(&mut self,serial:u32)->Result<bool,Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        // Clear before observing completion: a later hardware notification
        // remains pending and can wake the owner after this bounded poll.
        self.copy.irq.acknowledge_render(self.copy.device)?;
        let result=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.poll_engine_serial(serial);
        if let Err(ref err) = result && !matches!(err, Error::Host(HostError::Invalid)) {
            self.report_engine_fault(err);
        }
        result
    }
    pub(super) fn report_engine_fault(&self,error:&Error) {
        // Only the control owner may consume RX. The head can still be a
        // performance renewal reply while an independent engine is faulted.
        render_diagnostic(format_args!("gpu-fault {error:?}"));
    }

    pub fn qualify_render_outputs(&mut self)->Result<(usize,u32),Error> {
        let count=self.render_output_count();
        if count==0 || self.render_output_surface(count).is_ok() || self.render_acquire_output(count).is_ok() {return Err(HostError::Invalid.into());}
        let fast=(0..count).max_by_key(|i|self._rasters[*i].2.timing.refresh_millihz()).ok_or(HostError::Invalid)?;
        let mut stamps=alloc::vec![0u64;count];let mut overlaps=0;
        for _ in 0..12 {
            let mut leases=alloc::vec::Vec::new();
            for index in 0..count {
                let (id,_)=self.render_acquire_output(index)?;
                if self.render_acquire_output(index).is_ok() {return Err(HostError::Invalid.into());}
                leases.push(id);
            }
            for &id in &leases {
                // No producer references these initialized display buffers.
                unsafe {self.render_begin_scanout(id)?;}
                // Hardware may finish, but ownership requires observation.
                if unsafe {self.render_free_memory(id)}.is_ok() {return Err(HostError::Invalid.into());}
            }
            let start=self.copy.host.now_ns();
            loop {
                if let Some(stamp)=self.render_poll_scanout(leases[fast])? {
                    if stamp<=stamps[fast] {return Err(HostError::Invalid.into());}
                    stamps[fast]=stamp;break;
                }
                if self.copy.host.now_ns().saturating_sub(start)>2_000_000_000 {return Err(HostError::Timeout.into());}
                core::hint::spin_loop();
            }
            let old=leases[fast];
            // Other output leases remain pending and have not been polled.
            unsafe {self.render_free_memory(old)?;}
            if unsafe {self.render_free_memory(old)}.is_ok() {return Err(HostError::Invalid.into());}
            leases[fast]=self.render_acquire_output(fast)?.0;
            unsafe {self.render_begin_scanout(leases[fast])?;}
            if count>1 {overlaps+=1;}
            let mut done=alloc::vec![false;count];let start=self.copy.host.now_ns();
            while done.iter().any(|v|!*v) {
                for (index,&id) in leases.iter().enumerate() {
                    if done[index] {continue;}
                    if let Some(stamp)=self.render_poll_scanout(id)? {
                        if stamp<=stamps[index] {return Err(HostError::Invalid.into());}
                        stamps[index]=stamp;done[index]=true;
                    }
                }
                if self.copy.host.now_ns().saturating_sub(start)>2_000_000_000 {return Err(HostError::Timeout.into());}
            }
            for id in leases {unsafe {self.render_free_memory(id)?;}}
            if self.render_scanout_acquired() {return Err(HostError::Invalid.into());}
        }
        Ok((count,overlaps))
    }

    pub fn qualify_render_memory(&mut self)->Result<(),Error> {
        // Leave an actual performance reply at RX while querying invalid
        // receipts. Only the matching control transaction may consume it.
        let device=self.copy.device;let host=self.copy.host;
        self.control.finish(device,host)?;
        self.control.demand=Default::default();
        self.control.begin_active(device,host)?;
        let rx=self.control.rx;
        {
            let mut registers=device.bar_window(0,0x110000,4096)?;
            let mut reply=crate::nvidia_ce::ValueCompletion::new(1,host.now_ns(),5_000_000_000,10_000_000);
            loop {
                let ready=wire::occupied(registers.read32(0xc80)?,rx).map_err(Error::GspInit)?;
                if reply.poll(ready,host.now_ns()).map_err(|_|HostError::Timeout)? {break;}
                core::hint::spin_loop();
            }
        }
        if !matches!(self.render_poll_commands(0),Err(Error::Host(HostError::Invalid)))
            || !matches!(self.render_poll_engine_commands(0),Err(Error::Host(HostError::Invalid)))
            || self.control.rx!=rx {return Err(HostError::Invalid.into());}
        self.control.finish(device,host)?;
        if self.control.rx!=rx.wrapping_add(1) {return Err(HostError::Invalid.into());}

        // A busy VM must reject the request before taking a handle or extent.
        let capacity=self.render_vram_capacity()?;
        let handle=self.render.as_ref().ok_or(HostError::Invalid)?.next_vram;
        let serial=self.render_begin_completion()?;
        if !matches!(self.render_allocate_vram(65536,65536),Err(Error::Host(HostError::Denied)))
            || self.render_vram_capacity()?!=capacity || self.render.as_ref().ok_or(HostError::Invalid)?.next_vram!=handle {
            return Err(HostError::Invalid.into());
        }
        while !self.render_poll_commands(serial)? {core::hint::spin_loop();}
        for bytes in [4096,12288,69632].into_iter().cycle().take(12) {
            let id=self.render_allocate_memory(bytes,65536)?;
            let (va,cpu,len)=self.render_memory_map(id)?;
            if va&65535!=0 || len as u64!=bytes {return Err(HostError::Invalid.into());}
            for offset in 0..len {
                // SAFETY: new coherent allocation, no command refers to it yet.
                if unsafe {cpu.add(offset).read_volatile()}!=0 {return Err(HostError::Invalid.into());}
            }
            // SAFETY: host owns the bytes until publication. A graphics NOP is
            // fetched through the resource VA, followed by the channel fence.
            unsafe {cpu.cast::<u32>().write_volatile(0x80000040);}
            // Negative bounds/handle checks must leave admission usable.
            for (handle,offset,length) in [(0,0,4),(id,len,4),(id,0,0),(id,1,4)] {
                if unsafe {self.render_submit_memory(handle,offset,length)}.is_ok() {return Err(HostError::Invalid.into());}
            }
            unsafe {self.render_submit_memory(id,0,4)?;}
            if unsafe {cpu.cast::<u32>().read_volatile()}!=0x80000040 {return Err(HostError::Invalid.into());}
            // SAFETY: only the completed descriptor referenced this allocation;
            // no host pointer will be used again after freeing it.
            unsafe {self.render_free_memory(id)?;}
            if self.render_memory_map(id).is_ok() || unsafe {self.render_free_memory(id)}.is_ok() {return Err(HostError::Invalid.into());}
        }
        // Leave one live allocation: verified requester teardown must reclaim it.
        self.render_allocate_memory(8192,4096)?;Ok(())
    }

    pub fn qualify_render_views(&mut self)->Result<(),Error> {
        let a=self.render_allocate_memory(8192,4096)?;let b=self.render_allocate_memory(4096,4096)?;
        let commands=self.render_allocate_memory(4096,4096)?;
        let (_,ap,_) = self.render_memory_map(a)?;let (_,bp,_) = self.render_memory_map(b)?;
        // SAFETY: no command references these fresh coherent allocations yet.
        unsafe {ap.cast::<u32>().write_volatile(0x11112222);ap.add(4096).cast::<u32>().write_volatile(0x33334444);bp.cast::<u32>().write_volatile(0x55556666);}
        let (id,address)=self.render_allocate_view(12288,65536,0,None)?;
        unsafe {
            self.render_bind_view(id,0,8192,Some((a,0)))?;
            self.render_bind_view(id,4096,4096,Some((b,0)))?;
            self.render_bind_view(id,8192,4096,Some((commands,0)))?;
            for memory in [a,b,commands] {if self.render_free_memory(memory).is_ok() {return Err(HostError::Invalid.into());}}
            if self.render_free_view(id).is_ok() || self.render_bind_view(id,4096,4096,Some((b,4096))).is_ok() {return Err(HostError::Invalid.into());}
        }
        self.verify_view_copy(commands,address+8192,address,0x11112222)?;
        self.verify_view_copy(commands,address+8192,address+4096,0x55556666)?;
        unsafe {self.render_bind_view(id,4096,4096,Some((a,4096)))?;self.render_free_memory(b)?;}
        self.verify_view_copy(commands,address+8192,address+4096,0x33334444)?;
        unsafe {self.render_bind_view(id,0,12288,None)?;self.render_free_view(id)?;}
        let (reused,again)=self.render_allocate_view(12288,65536,0,Some(address))?;
        if reused==id || again!=address {return Err(HostError::Invalid.into());}
        unsafe {
            if self.render_bind_view(id,0,4096,Some((a,0))).is_ok() || self.render_free_view(id).is_ok() {return Err(HostError::Invalid.into());}
            self.render_bind_view(reused,0,4096,Some((a,4096)))?;
            self.render_bind_view(reused,8192,4096,Some((commands,0)))?;
            let hole=crate::nvidia_gr::Push {address:again+4096,bytes:4,incomplete:false,no_prefetch:false};
            if self.render_submit_commands(&[hole]).is_ok() {return Err(HostError::Invalid.into());}
        }
        self.verify_view_copy(commands,again+8192,again,0x33334444)?;
        unsafe {
            self.render_bind_view(reused,0,12288,None)?;self.render_free_view(reused)?;
            self.render_free_memory(a)?;self.render_free_memory(commands)?;
        }
        Ok(())
    }

    pub fn qualify_render_vram(&mut self)->Result<(),Error> {
        let before=self.render.as_ref().ok_or(HostError::Invalid)?.heap.capacity();
        let commands=self.render_allocate_memory(3*65536,65536)?;
        let (ram,cpu,_)=self.render_memory_map(commands)?;
        for cycle in 0..5u32 {
            let big=cycle>=3;
            let bytes=if cycle==1 {64<<20}else if cycle==4 {(2<<20)+65536}else{65536};
            let (memory,va)=self.render_allocate_vram_sized(bytes,65536,
                if big {crate::nvidia_gpu_vm::LeafSize::Big64K}else{crate::nvidia_gpu_vm::LeafSize::Small4K})?;
            if self.render_memory_map(memory).is_ok() {return Err(HostError::Invalid.into());}
            let (view,alias)=self.render_allocate_view(65536,65536,0,None)?;
            let alias=if big {
                // Big-page backing has no implicit small-page view aliases.
                if unsafe {self.render_bind_view(view,0,65536,Some((memory,0)))}.is_ok() {return Err(HostError::Invalid.into());}
                va
            }else{
                unsafe {self.render_bind_view(view,0,65536,Some((memory,0)))?;}
                if unsafe {self.render_free_memory(memory)}.is_ok() {return Err(HostError::Invalid.into());}
                alias
            };
            // Prefill and verify every 64-KiB block, including PD0 boundaries.
            for offset in (0..bytes).step_by(65536) {
                for i in 0..16384usize {
                    unsafe {cpu.add(65536).cast::<u32>().add(i).write_volatile((i as u32).wrapping_mul(0x1020305)^cycle^(offset as u32));}
                    unsafe {cpu.add(131072).cast::<u32>().add(i).write_volatile(0xa5a5a5a5);}
                }
                // Transfer every byte through real local memory, then fetch through
                // an independent VA binding. No CPU BAR mapping participates.
                for (source,destination) in [(ram+65536,va+offset),((if offset==0 {alias}else{va})+offset,ram+131072)] {
                    let words=crate::nvidia_ce::copy_methods(4,crate::nvidia_ce::CopyRect {
                        source,destination,source_pitch:65536,destination_pitch:65536,row_bytes:65536,rows:1}).map_err(|_|HostError::Invalid)?;
                    for (i,word) in words.into_iter().enumerate() {
                        unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}
                    }
                    unsafe {self.render_submit_memory(commands,0,60)?;}
                }
                for i in 0..16384usize {
                    if unsafe {cpu.add(131072).cast::<u32>().add(i).read_volatile()} != (i as u32).wrapping_mul(0x1020305)^cycle^(offset as u32) {
                        return Err(HostError::Invalid.into());
                    }
                }
            }
            // Exercise RM-derived raw scrub on plain owned VRAM only. This
            // does not qualify compressed tags or enable compressed images.
            let mut offset=0;
            while offset<bytes {
                let chunk=(bytes-offset).min(crate::nvidia_ce::SCRUB_MAX_BYTES);
                let words=crate::nvidia_ce::scrub_virtual(0xc7b5,4,va+offset,chunk)
                    .map_err(|_|HostError::Invalid)?;
                for (i,&word) in words.iter().enumerate() {
                    unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}
                }
                // Owned submission appends the CE SYS-flush release and waits
                // all engine fences plus FIFO retirement before rewriting words.
                unsafe {self.render_submit_memory(commands,0,words.len()*4)?;}
                offset+=chunk;
            }
            for offset in (0..bytes).step_by(65536) {
                for i in 0..16384usize {
                    unsafe {cpu.add(131072).cast::<u32>().add(i).write_volatile(0xa5a5a5a5);}
                }
                let words=crate::nvidia_ce::copy_methods(4,crate::nvidia_ce::CopyRect {
                    source:va+offset,destination:ram+131072,source_pitch:65536,
                    destination_pitch:65536,row_bytes:65536,rows:1})
                    .map_err(|_|HostError::Invalid)?;
                for (i,word) in words.into_iter().enumerate() {
                    unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}
                }
                unsafe {self.render_submit_memory(commands,0,60)?;}
                for i in 0..16384usize {
                    if unsafe {cpu.add(131072).cast::<u32>().add(i).read_volatile()}!=0 {
                        return Err(HostError::Invalid.into());
                    }
                }
            }
            unsafe {
                if !big {self.render_bind_view(view,0,65536,None)?;}
                self.render_free_view(view)?;
                self.render_free_memory(memory)?;
                if self.render_free_memory(memory).is_ok() {return Err(HostError::Invalid.into());}
            }
        }
        unsafe {self.render_free_memory(commands)?;}
        // Also exercise shutdown with a live mapped allocation: RM backing is
        // released only after channel destruction and external-root removal.
        self.render_allocate_vram(65536,65536)?;
        let after=self.render.as_ref().ok_or(HostError::Invalid)?.heap.capacity();
        // Only the final live allocation remains. Query accounting must reflect
        // its existence; do not advertise physical capacity as allocatable heap.
        if before.0!=after.0 || before.1.checked_sub(after.1)!=Some(65536) {

            render_output(alloc::format!("AluminOS: MESA VRAM accounting before={before:?} after={after:?}\n").as_bytes());
            return Err(HostError::Invalid.into());
        }
        Ok(())
    }

    pub fn qualify_render_compressed(&mut self)->Result<(),Error> {
        let before=self.render_vram_capacity()?;
        let commands=self.render_allocate_memory(3*65536,65536)?;
        let (ram,cpu,_)=self.render_memory_map(commands)?;
        let mut previous=None;
        for cycle in 0..2u32 {
            let (memory,va)=self.render_allocate_tiled_vram(3*65536,65536,8,0)?;
            let physical={let r=self.render.as_ref().unwrap();let handle=r.channel.vram_handle(memory).ok_or(HostError::Invalid)?;
                r.vram.iter().find(|(h,_)|*h==handle).ok_or(HostError::Invalid)?.1.address()};
            if previous.is_some_and(|old|old!=physical) {return Err(HostError::Invalid.into());}
            previous=Some(physical);
            for offset in (0..3*65536u64).step_by(65536) {
                // First observe initialization through the compressed mapping,
                // then write and read every logical byte. Raw BAR is never read.
                for phase in 0..2 {
                    for i in 0..16384usize {
                        unsafe {cpu.add(65536).cast::<u32>().add(i).write_volatile((i as u32).wrapping_mul(0x1020305)^cycle^(offset as u32));}
                        unsafe {cpu.add(131072).cast::<u32>().add(i).write_volatile(0xa5a5a5a5);}
                    }
                    let transfers=[(ram+65536,va+offset),(va+offset,ram+131072)];
                    for &(source,destination) in &transfers[if phase==0 {1}else{0}..] {
                        let words=crate::nvidia_ce::copy_methods(4,crate::nvidia_ce::CopyRect {
                            source,destination,source_pitch:65536,destination_pitch:65536,row_bytes:65536,rows:1}).map_err(|_|HostError::Invalid)?;
                        for (i,word) in words.into_iter().enumerate() {
                            unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}
                        }
                        unsafe {self.render_submit_memory(commands,0,60)?;}
                    }
                    for i in 0..16384usize {
                        let expected=if phase==0 {0}else{(i as u32).wrapping_mul(0x1020305)^cycle^(offset as u32)};
                        if unsafe {cpu.add(131072).cast::<u32>().add(i).read_volatile()}!=expected {return Err(HostError::Invalid.into());}
                    }
                }
            }
            unsafe {self.render_free_memory(memory)?;}
        }
        unsafe {self.render_free_memory(commands)?;}
        if self.render_vram_capacity()?!=before {return Err(HostError::Invalid.into());}
        render_output(b"AluminOS: MESA raw-compressed allocation kind=8 page=65536 tag=1 logical-copy=verified physical-reuse=verified scrub=verified compression-ratio=unmeasured\n");
        Ok(())
    }

    fn verify_view_copy(&mut self,commands:u64,command_address:u64,source:u64,expected:u32)->Result<(),Error> {
        let (va,cpu,_)=self.render_memory_map(commands)?;
        let words=crate::nvidia_ce::copy_methods(4,crate::nvidia_ce::CopyRect {source,destination:va+512,
            source_pitch:4,destination_pitch:4,row_bytes:4,rows:1}).map_err(|_|HostError::Invalid)?;
        // Copy is already bound on subchannel 4 by the native queue. Retain
        // that queried engine ID; only upload geometry and launch methods.
        for (i,word) in words.into_iter().enumerate() {
            unsafe {cpu.cast::<u32>().add(i).write_volatile(word);}
        }
        unsafe {cpu.add(512).cast::<u32>().write_volatile(0xa5a5a5a5);}
        let push=crate::nvidia_gr::Push {address:command_address,bytes:60,incomplete:false,no_prefetch:false};
        // SAFETY: both command alias and source binding retain their backing;
        // no CPU writes resume until all three engines and FIFO have drained.
        unsafe {self.render_submit_commands(&[push])?;}
        if unsafe {cpu.add(512).cast::<u32>().read_volatile()}!=expected {return Err(HostError::Invalid.into());}
        Ok(())
    }
    pub(super) fn close_render(&mut self)->Result<(),Error> {
        if self.render.is_none() {return Ok(());}
        // Open pools retain output exclusivity even after their imports retire.
        // No firmware/channel teardown may silently abandon that ownership.
        if self.render_scanout_acquired() || self.cpu_vram.as_ref().is_some_and(|p|!p.allocations.is_empty()) {return Err(HostError::Denied.into());}
        self.render.as_ref().ok_or(HostError::Invalid)?.channel.require_idle()?;
        self.close_video_queue()?;
        self.render_control(GROUP,0xa06c0101,&[0,0,0])?;
        for (parent,object) in [(CHANNEL,COPY),(CHANNEL,COMPUTE),(CHANNEL,OBJECT),(GROUP,CHANNEL),(GROUP,CONTEXT),(self._rm_state.0,GROUP)] {
            self.render_request(wire::rm_free(self.control.sequence,self.control.client,parent,object).map_err(Error::GspInit)?)?;
        }
        unset_external_root(self.copy.device,self.copy.host,&mut self.control.queues,&mut self.control.tx,&mut self.control.rx,
            &mut self.control.sequence,self.control.client,self._rm_state.0,VA)?;
        while let Some(handle)=self.render.as_ref().unwrap().vram.last().map(|(h,_)|*h) {
            self.render_request(wire::rm_free(self.control.sequence,self.control.client,self._rm_state.0,handle).map_err(Error::GspInit)?)?;
            let render=self.render.as_mut().unwrap();
            let (_,lease)=render.vram.pop().unwrap();
            render.heap.release(&lease).map_err(|_|HostError::Invalid)?;
            publish_budget(&render.heap);
        }
        self.close_cpu_vram()?;
        // Scratch stays reserved through reset, even after RM aliases retire.
        for index in 0..self.render.as_ref().unwrap().scratch_vram.len() {
            let handle=self.render.as_ref().unwrap().scratch_vram[index].0;
            self.render_request(wire::rm_free(self.control.sequence,self.control.client,self._rm_state.0,handle).map_err(Error::GspInit)?)?;
        }
        for object in [MEMORY,VA] {self.render_request(wire::rm_free(self.control.sequence,self.control.client,self._rm_state.0,object).map_err(Error::GspInit)?)?;}
        self.render.as_mut().unwrap().live=false;
        crate::VRAM_BUDGET.with(|budget| *budget = None);
        Ok(())
    }
}
