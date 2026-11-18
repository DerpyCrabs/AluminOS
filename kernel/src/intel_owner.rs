//! Serialized native ANV callback provider, borrowing the admitted Intel owner.
//! C retains every allocation and joins CPU users before release. These calls
//! run synchronously on the device home; there is no process-global GPU state.
#![deny(unsafe_op_in_unsafe_fn)]
use super::*;
use alloc::vec::Vec;
use core::ffi::c_void;
const OK:i32=0;const INVALID:i32=1;const NOMEM:i32=2;const BUSY:i32=3;const LOST:i32=4;
type Buffer=dma::DeviceBuffer<'static,'static,'static,'static>;
#[repr(C)]
#[derive(Default)]
pub struct Allocation{pub token:u64,pub size:u64,pub cpu:*mut u8}
#[repr(C)]
#[derive(Default)]
pub struct Completion{pub sequence:u64,pub irq_identity:u32}
#[repr(C)]
pub struct Operations{
    pub allocate:unsafe extern "C" fn(*mut c_void,u64,u8,*mut Allocation)->i32,
    pub release:unsafe extern "C" fn(*mut c_void,u64)->i32,
    pub bind:unsafe extern "C" fn(*mut c_void,u64,u64,u64,u8)->i32,
    pub unbind:unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32,
    pub execute:unsafe extern "C" fn(*mut c_void,u64,u64,u64,*mut Completion)->i32,
    pub zero_range:unsafe extern "C" fn(*mut c_void,u64,u64,bool)->i32,
    pub execute_video:unsafe extern "C" fn(*mut c_void,u64,u64,u64,*mut Completion)->i32,
    pub submit_render:Option<unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32>,
    pub retire_render:Option<unsafe extern "C" fn(*mut c_void,u64,*mut Completion)->i32>,
    pub poll_render:Option<unsafe extern "C" fn(*mut c_void,u64,*mut Completion)->i32>,
}
const _:()={
    assert!(core::mem::size_of::<Allocation>()==24);
    assert!(core::mem::offset_of!(Allocation,cpu)==16);
    assert!(core::mem::size_of::<Completion>()==16);
    assert!(core::mem::offset_of!(Completion,irq_identity)==8);
    assert!(core::mem::size_of::<Operations>()==80);
    assert!(core::mem::offset_of!(Operations,zero_range)==40);
};
pub const OPERATIONS:Operations=Operations{allocate,release,bind,unbind,execute,zero_range,execute_video,submit_render:None,retire_render:None,poll_render:None};
struct Record{token:u64,pat:u8,buffer:Buffer,address:Option<u64>,scanout:Option<u32>}
pub struct Provider<'a>{
    memory:&'a mut Memory,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    route:Option<crate::pci_device::MsiRoute>,
    #[cfg(feature="native-smp")]
    interrupts:Option<crate::completion_event::Registration>,
    wake:Option<gt::RenderWake>,records:Vec<Record>,next_token:u64,
    ct_send:Vec<u32>,ct_recv:Vec<u32>,
    zero_page:Option<Buffer>,zero:Option<crate::intel_ppgtt::ZeroRange>,
    base_sequence:u64,client_sequence:u64,disabled:bool,lost:bool,
    boosted:bool,waitboosts:u64,
    prefix_receipt:Option<u64>, render_pairs:u64, overlapped_pairs:u64,
    pub error:Option<Error>,
}
impl<'a> Provider<'a>{
    pub fn new(memory:&'a mut Memory,device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost)->Result<Self,Error>{
        if !memory.domain.belongs_to(device) || !memory.executed || !memory.rcs_registered || memory.retirement_attempted {
            return Err(Error::Io(HostError::Denied));
        }
        let disabled=memory.owner_disabled.is_some();
        let base_sequence=memory.rcs_queue.last_sequence().ok_or(Error::Io(HostError::Denied))?;
        let pages=memory.frames.allocate(1,1).map_err(|_|Error::Io(HostError::NoMemory))?;
        let mut zero=memory.domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)?;
        zero.as_bytes_mut().fill(0);
        let route=device.enable_msi(memory.domain)?;
        let provider=Self{memory,device,host,route:Some(route),
            #[cfg(feature="native-smp")] interrupts:None,
            wake:None,records:Vec::new(),next_token:1,
            ct_send:alloc::vec![0;ct_setup::H2G_BYTES/4],ct_recv:alloc::vec![0;ct_setup::G2H_BYTES/4],
            zero_page:Some(zero.publish()),zero:None,base_sequence,client_sequence:0,
            disabled,lost:false,boosted:false,waitboosts:0,prefix_receipt:None,render_pairs:0,overlapped_pairs:0,error:None};
        let mut bus=Registers{device,window:None,base:0,pending_reads:0,host};
        crate::intel_irq::arm(&mut bus).map_err(Error::Irq)?;
        Ok(provider)
    }
    #[cfg(feature="native-smp")]
    pub fn enable_irq_wait(&mut self)->Result<(),Error>{
        let route=self.route.as_ref().ok_or(Error::Io(HostError::Denied))?;
        let home=crate::arch::runtime::current_cpu_index().ok_or(Error::Io(HostError::Denied))?;
        self.interrupts=Some(crate::completion_event::Registration::new(home,route.binding.source())
            .ok_or(Error::Io(HostError::NoMemory))?);
        Ok(())
    }
    pub fn allocation_count(&self)->usize {self.records.len()}
    pub fn allocated_bytes(&self)->u64 {self.records.iter().map(|r|r.buffer.len() as u64).sum()}
    fn set_boost(&mut self,boost:bool)->Result<(),Error>{
        if self.boosted==boost{return Ok(());}
        let (min,max)=self.memory.slpc_range_mhz;
        if min==0 || min>=max{return Ok(());}
        let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
        let queue=self.memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let start=self.host.now_ns();
        loop {
            let sent=gt::RenderWake::with(self.wake.as_ref(),&mut bus,|regs|{
                let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut self.memory.ct,registers:regs};
                Ok(queue.try_set_min_frequency(&mut io,if boost{max}else{min},&mut self.ct_send))
            }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            if sent{self.boosted=boost;if boost{self.waitboosts+=1;}return Ok(());}
            if boost{return Ok(());}
            if self.host.now_ns().wrapping_sub(start)>=100_000_000{return Err(Error::Io(HostError::Denied));}
            core::hint::spin_loop();
        }
    }
    #[cfg(feature="native-smp")]
    fn boost_wait(&mut self,status:i32)->i32{
        if let Some(sequence)=self.memory.rcs_queue.pending_sequence(){
            // SAFETY: the retained coherent GGTT status page belongs to this render queue.
            match unsafe{self.memory.fence.read_u64(128)} {
                Ok(started) if started<sequence=>if let Err(error)=self.set_boost(true){return self.fail(error);},
                Err(error)=>return self.fail(Error::Mapping(error)),
                _=>{}
            }
        }
        status
    }
    fn fail(&mut self,error:Error)->i32{
        crate::application_runtime::output(alloc::format!("AluminOS: Intel GPU owner lost: {error:?}\n").as_bytes());
        self.lost=true;self.memory.executed=false;self.error=Some(error);LOST}
    fn mappings(&self,change:Option<(u64,Option<u64>)>)->Result<Vec<crate::intel_ppgtt::Mapping>,i32>{
        let mut mappings=Vec::new();mappings.try_reserve(self.records.len()).map_err(|_|NOMEM)?;
        for record in &self.records{
            let address=match change{Some((token,address)) if token==record.token=>address,_=>record.address};
            if let Some(gpu)=address{mappings.push(crate::intel_ppgtt::Mapping{
                gpu,dma:record.buffer.address().get(),bytes:record.buffer.len() as u64,writable:true,pat:record.pat});}
        }
        Ok(mappings)
    }
    pub fn scanout_address(&self,address:u64)->Option<u32> {
        self.records.iter().find(|r|r.address==Some(address))?.scanout
    }
    /// Stable GGTT address for a dedicated ANV scanout allocation. Slots above
    /// the boot mappings permit old and replacement swapchains to coexist.
    pub fn scanout_mapping(&mut self,address:u64,install:bool)->Result<(),i32> {
        const SLOT:u32=16<<20;
        if self.lost {return Err(LOST);}
        let index=self.records.iter().position(|r|r.address==Some(address)).ok_or(INVALID)?;
        let record=&self.records[index];
        let bytes=record.buffer.len() as u64;
        if bytes<display_timing::SCANOUT_BYTES as u64 || bytes>u64::from(SLOT) {return Err(INVALID);}
        let base=if install {
            if record.scanout.is_some(){return Err(BUSY);}
            (16..32).map(|i|i*SLOT).find(|base|self.records.iter().all(|r|r.scanout!=Some(*base))).ok_or(NOMEM)?
        } else {record.scanout.ok_or(INVALID)?};
        let mapping=ggtt::Mapping{gpu:u64::from(base),dma:record.buffer.address().get(),bytes,pat:2};
        let memory=&mut self.memory;
        let scratch=(!install).then(||memory.scratch.address().get());
        let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
        let result=(||{
            if install && self.wake.is_none(){ self.wake=Some(gt::RenderWake::acquire(&mut bus).map_err(Error::Wake)?); }
            ggtt::write_range(&mut bus,memory.geometry,mapping,scratch).map_err(|e|match e{
                ggtt::InstallError::Layout(_)=>Error::Io(HostError::Denied),
                ggtt::InstallError::Io(f)=>Error::Wake(gt::Error::Io(f)),
            })?;
            let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            gt::RenderWake::with(self.wake.as_ref(),&mut bus,|regs|{
                let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut memory.ct,registers:regs};
                Ok(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::GuC,&mut io,&mut self.ct_send,&mut self.ct_recv,&mut out))
            }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            if let Some(queue)=memory.media_queue.as_mut(){
                gt::with_forcewake(&mut MediaRegisters(&mut bus),|regs|{
                    let mut io=CtIo{notify:crate::intel_guc_mmio::MEDIA_NOTIFY,memory:&mut memory.media_ct,registers:regs.0};
                    Ok(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::GuC,&mut io,&mut self.ct_send,&mut self.ct_recv,&mut out))
                }).map_err(Error::Wake)?.map_err(Error::Ct)?;
            }
            Ok(())
        })();
        if let Err(e)=result{return Err(self.fail(e));}
        self.records[index].scanout=install.then_some(base);
        if !install && self.records.iter().all(|r|r.scanout.is_none()) {
            if let Some(wake)=self.wake.take() {
                if let Err(e)=wake.release(&mut bus){return Err(self.fail(Error::Wake(e)));}
            }
        }
        Ok(())
    }
    fn update(&mut self,mappings:&[crate::intel_ppgtt::Mapping],zero:Option<crate::intel_ppgtt::ZeroRange>)->i32{
        let result=(||{
            let memory=&mut self.memory;
            let registers=self.device.bar_window(0,0,65536)?;
            let mut bus=Registers{device:self.device,window:Some(registers),base:0,pending_reads:0,host:self.host};
            let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
            disable_vcs(memory, &mut bus, &mut self.ct_send, &mut self.ct_recv, &mut out)?;
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let root=memory.ppgtt.address().get();
            let mut io=PpgttIo{tables:&mut memory.ppgtt,ct:&mut memory.ct,queue,registers:&mut bus,
                send:&mut self.ct_send,recv:&mut self.ct_recv,out:&mut out,wake:self.wake.as_ref(),already_disabled:self.disabled};
            Ok(memory.ppgtt_updates.replace(&mut io,memory.ppgtt_staging.as_bytes_mut(),root,mappings,zero))
        })();
        match result{
            Ok(Ok((disabled,_)))=>{
                if let Some(reply)=disabled{self.memory.owner_disabled=Some(reply);}
                self.disabled=true;OK
            },
            Ok(Err(crate::intel_ppgtt::UpdateError::Build(crate::intel_ppgtt::Error::Capacity)))=>NOMEM,
            Ok(Err(crate::intel_ppgtt::UpdateError::Build(_)))=>INVALID,
            Ok(Err(crate::intel_ppgtt::UpdateError::Lost))=>self.fail(Error::Io(HostError::Denied)),
            Ok(Err(crate::intel_ppgtt::UpdateError::Io(e)))|Err(e)=>self.fail(e),
        }
    }
    fn cleanup_irq(&mut self)->Result<(),Error>{
        if let Some(wake)=self.wake.take(){
            let mut bus=Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host};
            wake.release(&mut bus).map_err(Error::Wake)?;
        }
        #[cfg(feature="native-smp")]
        drop(self.interrupts.take());
        if let Some(route)=self.route.take(){
            let masked=(||{
                let registers=self.device.bar_window(0,0,65536)?;
                let mut bus=Registers{device:self.device,window:Some(registers),base:0,pending_reads:0,host:self.host};
                crate::intel_irq::mask(&mut bus).map_err(Error::Irq)
            })();
            let disabled=self.device.disable_msi(route).map_err(Error::Io);
            masked?;disabled?;
        }
        Ok(())
    }
    pub fn finish(mut self)->Result<(),Error>{
        if self.lost || !self.records.is_empty() || self.zero.is_some(){return Err(Error::Io(HostError::Denied));}
        if self.render_pairs!=0 {
            crate::application_runtime::output(alloc::format!("AluminOS: Intel GuC waitboosts={} active={} range-mhz={:?}\n",self.waitboosts,self.boosted,self.memory.slpc_range_mhz).as_bytes());
            crate::application_runtime::output(alloc::format!("AluminOS: Intel render pairs={} first-fence-pending-after-second-kick={}\n",self.render_pairs,self.overlapped_pairs).as_bytes());
        }
        self.cleanup_irq()?;
        // SAFETY: the zero reservation was removed with heavy invalidation;
        // no allocation or C mapping ever exposes the private zero page.
        if let Some(zero)=self.zero_page.take(){drop(unsafe{zero.reclaim_quiesced()});}
        Ok(())
    }
}
impl Drop for Provider<'_>{
    fn drop(&mut self){
        if self.set_boost(false).is_err(){self.memory.executed=false;}
        if self.cleanup_irq().is_err(){self.memory.executed=false;}
        // DeviceBuffer retains backing on every unfinished or failed path.
    }
}
// SAFETY of every callback: the C adapter lends this live provider exclusively,
// and output structures for this synchronous call. Returned CPU views are held
// until release and joined before execute/release; no callback may reenter it.
unsafe extern "C" fn allocate(context:*mut c_void,bytes:u64,pat:u8,out:*mut Allocation)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    if bytes==0 || bytes%4096!=0 || bytes>isize::MAX as u64{return INVALID;}
    if p.next_token==0{return NOMEM;}
    if p.records.try_reserve(1).is_err(){return NOMEM;}
    let backing = match pat {
        1 => p.memory.frames.allocate_wc(bytes/4096),
        3 => p.memory.frames.allocate(bytes/4096,1),
        _ => return INVALID,
    };
    let pages=match backing{Ok(pages)=>pages,Err(_)=>return NOMEM};
    let mut cpu=match p.memory.domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1){Ok(cpu)=>cpu,Err(_)=>return INVALID};
    cpu.as_bytes_mut().fill(0);let pointer=cpu.as_bytes_mut().as_mut_ptr();
    let token=p.next_token;p.next_token=p.next_token.checked_add(1).unwrap_or(0);
    p.records.push(Record{token,pat,buffer:cpu.publish(),address:None,scanout:None});
    unsafe{out.write(Allocation{token,size:bytes,cpu:pointer});}OK
}
unsafe extern "C" fn release(context:*mut c_void,token:u64)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    let Some(index)=p.records.iter().position(|r|r.token==token)else{return INVALID;};
    if p.records[index].address.is_some(){return BUSY;}
    let record=p.records.remove(index);
    // SAFETY: either never bound, or unbound after GPU retirement and heavy
    // invalidation. The C owner has joined all mapped CPU users before release.
    drop(unsafe{record.buffer.reclaim_quiesced()});OK
}
unsafe extern "C" fn bind(context:*mut c_void,token:u64,address:u64,bytes:u64,pat:u8)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    let Some(index)=p.records.iter().position(|r|r.token==token)else{return INVALID;};
    if address==0 || address%4096!=0 || address>=1<<48 ||
        p.records[index].address.is_some() || bytes!=p.records[index].buffer.len() as u64 || pat!=p.records[index].pat{return INVALID;}
    let mappings=match p.mappings(Some((token,Some(address)))){Ok(m)=>m,Err(e)=>return e};
    let result=p.update(&mappings,p.zero);
    if result==OK{p.records[index].address=Some(address);}result
}
unsafe extern "C" fn unbind(context:*mut c_void,token:u64,address:u64,bytes:u64)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    let Some(index)=p.records.iter().position(|r|r.token==token)else{return INVALID;};
    if p.records[index].scanout.is_some(){return BUSY;}
    if p.records[index].address!=Some(address) || bytes!=p.records[index].buffer.len() as u64{return INVALID;}
    let mappings=match p.mappings(Some((token,None))){Ok(m)=>m,Err(e)=>return e};
    let result=p.update(&mappings,p.zero);
    if result==OK{p.records[index].address=None;}result
}
unsafe extern "C" fn zero_range(context:*mut c_void,address:u64,bytes:u64,install:bool)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    if install && p.zero.is_some(){return BUSY;}
    if !install && !p.zero.is_some_and(|z|z.gpu==address && z.bytes==bytes){return INVALID;}
    let end=match address.checked_add(bytes){Some(e) if e<=1<<48=>e,_=>return INVALID};
    if address==0 || address%4096!=0 || bytes==0 || bytes%4096!=0{return INVALID;}
    for r in &p.records{
        if r.address.is_some_and(|gpu|gpu<end && address<gpu+r.buffer.len() as u64){return BUSY;}
    }
    let zero=if install{Some(crate::intel_ppgtt::ZeroRange{gpu:address,bytes,
        page_dma:p.zero_page.as_ref().unwrap().address().get()})}else{None};
    let mappings=match p.mappings(None){Ok(m)=>m,Err(e)=>return e};
    let result=p.update(&mappings,zero);if result==OK{p.zero=zero;}result
}
unsafe extern "C" fn execute(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32{
    unsafe { execute_engine(context,address,bytes,sequence,out,false,false) }
}
unsafe extern "C" fn execute_video(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32 {
    unsafe { execute_engine(context,address,bytes,sequence,out,true,false) }
}
unsafe fn execute_engine(context:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion,video:bool,defer:bool)->i32 {
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    if address==0 || address%8!=0 || sequence==0 || sequence<=p.client_sequence || bytes==0 || bytes%4!=0{return INVALID;}
    if !p.records.iter().any(|r|r.address.is_some_and(|gpu|
        address>=gpu && address-gpu<r.buffer.len() as u64 && bytes<=r.buffer.len() as u64-(address-gpu))){return INVALID;}
    let Some(hardware_sequence)=p.base_sequence.checked_add(sequence)else{return p.fail(Error::Io(HostError::Denied));};
    p.client_sequence=sequence;
    // All admitted batch resources use coherent PAT[3]. This publication
    // barrier orders CPU writes to every resource before the engine kick.
    crate::arch::dma::before_doorbell();
    if video {
        return match execute_vcs(p.memory,p.device,p.host,address) {
            Ok(()) => { unsafe { out.write(Completion{sequence,irq_identity:0}); } OK }
            Err(e) => p.fail(e),
        };
    }
    render_packet(p,Some((address,hardware_sequence)),defer,out)
}

fn render_packet(p:&mut Provider<'_>,submission:Option<(u64,u64)>,defer:bool,out:*mut Completion)->i32 {
    let out_is_null=out.is_null();
    let result=(||{
        let memory=&mut p.memory;
        let mut bus=Registers{device:p.device,window:None,base:0,pending_reads:0,host:p.host};
        let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
        let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        #[cfg(feature="native-smp")]
        let irq_event=p.interrupts.as_ref().map(|registration|registration.interrupt_event());
        let mut io=RcsIo{ring:&mut memory.ring,context:&mut memory.context,
            fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,registers:&mut bus,
            route:p.route.as_ref().ok_or(Error::Io(HostError::Denied))?,send:&mut p.ct_send,recv:&mut p.ct_recv,out:&mut out,
            #[cfg(feature="native-smp")] irq_event:irq_event.as_deref(),
            wake:p.wake.as_ref(),first:false,resume:p.disabled};
        let queue=&mut memory.rcs_queue;
        if submission.is_none() && queue.pending_sequence().is_none() && queue.prefix_sequence().is_some() {
            queue.seal_prefix(&mut io,0x07400000).map_err(|error|match error{
                crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})?;
        }
        let result=match submission {
            Some((address,sequence)) if defer && out_is_null && queue.prefix_sequence().is_none()=>{
                queue.submit_prefix(&mut io,address,0x07400040,sequence).map(|()|{
                    p.prefix_receipt=Some(sequence);
                    p.disabled=false;
                    memory.owner_disabled=None;
                    None
                })
            }
            Some((address,sequence)) if defer=>queue.submit(&mut io,address,0x07400000,sequence).map(|()|None),
            Some((address,sequence))=>queue.execute(&mut io,address,0x07400000,sequence).map(Some),
            None if defer=>queue.poll(&mut io),
            None=>queue.retire(&mut io).map(Some),
        };
        result.map_err(|error|match error{
            crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})
    })();
    match result{
        Ok(None) if submission.is_none()=>BUSY,
        Ok(None)=>{
            if out_is_null && submission.is_some() && p.memory.rcs_queue.prefix_sequence().is_none() {
                p.render_pairs+=1;
                if let Some(first)=p.prefix_receipt {
                    // SAFETY: coherent status word of the still-retained first packet.
                    match unsafe{p.memory.fence.read_u64(64)} {
                        Ok(value) if value!=first=>p.overlapped_pairs+=1,
                        Err(error)=>return p.fail(Error::Mapping(error)),
                        _=>{}
                    }
                }
            }
            OK
        },
        Ok(Some(receipt))=>{
            if let Err(error)=p.set_boost(false){return p.fail(error);}
            if p.memory.rcs_queue.prefix_sequence().is_some() {
                // A newer prefix follows this acknowledged terminal. Its batch
                // and status slot stay live until a later terminal retires.
                unsafe{out.write(Completion{sequence:receipt.sequence-p.base_sequence,irq_identity:0});}
                return BUSY;
            }
            if let Some(expected)=p.prefix_receipt.take(){
                // SAFETY: the terminal GPU receipt retired this coherent write.
                if unsafe{p.memory.fence.read_u64(64)}.ok()!=Some(expected){
                    return p.fail(Error::Io(HostError::Denied));
                }
            }
            p.disabled=false;p.memory.owner_disabled=None;
            unsafe{out.write(Completion{sequence:receipt.sequence-p.base_sequence,irq_identity:receipt.identity});}OK
        },
        Err(e)=>p.fail(e),
    }
}

/// Execute the actual callback ABI on hardware before the C runtime is ready.
/// This is provider qualification, not Vulkan instance/device creation.
pub fn qualify(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<(),Error>{
    let mut provider=Provider::new(memory,device,host)?;
    let context=(&mut provider as *mut Provider<'_>).cast::<c_void>();
    let ops=&OPERATIONS;
    macro_rules! check {($stage:expr,$call:expr,$expected:expr)=>{{
        // SAFETY: this synchronous test owns the live provider exclusively;
        // output pointers and CPU backing remain live until explicit release.
        let status=unsafe{$call};
        if status!=$expected{return Err(provider.error.take().unwrap_or(Error::Owner{stage:$stage,status}));}
    }}}
    const BASE:u64=0x8000000000;const BYTES:u64=8<<30;
    let mut target=Allocation::default();let mut batch=Allocation::default();let mut alternate=Allocation::default();
    check!(1,(ops.zero_range)(context,BASE,BYTES,true),OK);
    check!(2,(ops.allocate)(context,4096,3,&mut target),OK);
    check!(3,(ops.allocate)(context,4096,3,&mut batch),OK);
    check!(4,(ops.allocate)(context,4096,3,&mut alternate),OK);
    check!(26,(ops.bind)(context,target.token,BASE+1,4096,3),INVALID);
    check!(27,(ops.bind)(context,target.token,0,4096,3),INVALID);
    check!(28,(ops.bind)(context,target.token,BASE+4096,4096,2),INVALID);
    check!(5,(ops.bind)(context,target.token,BASE+4096,4096,3),OK);
    check!(6,(ops.bind)(context,batch.token,BASE+8192,4096,3),OK);
    check!(7,(ops.bind)(context,alternate.token,BASE+12288,4096,3),OK);
    check!(8,(ops.release)(context,target.token),BUSY);
    check!(9,(ops.zero_range)(context,BASE,BYTES,false),BUSY);
    let store=crate::intel_lrc::store_batch(BASE+4096,0xa11c0001).map_err(Error::Lrc)?;
    let mut words=Vec::new();words.extend_from_slice(&store[..4]);
    // Intel MI_COPY_MEM_MEM (gen80 inherited by gen125): length 5, opcode 46,
    // source/destination PPGTT, a single dword. Read both ends of the 8-GiB
    // reservation into separate nonzero CPU-initialized words.
    for (destination,source) in [(BASE+12288,BASE),(BASE+12292,BASE+BYTES-4)]{
        words.extend_from_slice(&[(46<<23)|3,destination as u32,(destination>>32) as u32,source as u32,(source>>32) as u32]);
    }
    words.push(0x0a<<23);
    // SAFETY: no GPU submission references these freshly allocated buffers.
    unsafe{
        for (index,word) in words.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}
        alternate.cpu.cast::<u32>().write(0xdeadbeef);alternate.cpu.cast::<u32>().add(1).write(0xdeadbeef);
    }
    let mut completion=Completion::default();
    check!(29,(ops.execute)(context,BASE+8196,words.len() as u64*4,1,&mut completion),INVALID);
    check!(30,(ops.execute)(context,BASE+8192,8192,1,&mut completion),INVALID);
    check!(10,(ops.execute)(context,BASE+8192,words.len() as u64*4,1,&mut completion),OK);
    // SAFETY: callback validated GPU fence/IRQ and cache retirement.
    let observed=unsafe{[target.cpu.cast::<u32>().read_volatile(),alternate.cpu.cast::<u32>().read_volatile(),alternate.cpu.cast::<u32>().add(1).read_volatile()]};
    if completion.sequence!=1 || completion.irq_identity!=0x80000001 || observed!=[0xa11c0001,0,0]{return Err(Error::Owner{stage:11,status:LOST});}
    check!(12,(ops.unbind)(context,target.token,BASE+4096,4096),OK);
    let copy=[(46<<23)|3,(BASE+12296) as u32,((BASE+12296)>>32) as u32,
        (BASE+4096) as u32,((BASE+4096)>>32) as u32,0x0a<<23];
    // SAFETY: preceding work retired; CPU and GPU accesses do not overlap.
    unsafe{
        for (index,word) in copy.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}
        alternate.cpu.cast::<u32>().add(2).write(0xdeadbeef);
    }
    check!(13,(ops.execute)(context,BASE+8192,24,2,&mut completion),OK);
    // SAFETY: the old target remains owned, but no longer has a GPU mapping.
    let old=unsafe{target.cpu.cast::<u32>().read_volatile()};
    let fallback=unsafe{alternate.cpu.cast::<u32>().add(2).read_volatile()};
    if old!=0xa11c0001 || fallback!=0 || completion.sequence!=2{return Err(Error::Owner{stage:14,status:LOST});}
    check!(15,(ops.release)(context,target.token),OK);
    check!(16,(ops.unbind)(context,alternate.token,BASE+12288,4096),OK);
    check!(17,(ops.bind)(context,alternate.token,BASE+4096,4096,3),OK);
    let store=crate::intel_lrc::store_batch(BASE+4096,0xa11c0002).map_err(Error::Lrc)?;
    // SAFETY: no in-flight work; the command allocation is still retained.
    unsafe{for (index,word) in store.iter().enumerate(){batch.cpu.cast::<u32>().add(index).write(*word);}}
    check!(18,(ops.execute)(context,BASE+8192,20,3,&mut completion),OK);
    let replacement=unsafe{alternate.cpu.cast::<u32>().read_volatile()};
    if replacement!=0xa11c0002 || completion.sequence!=3{return Err(Error::Owner{stage:19,status:LOST});}
    check!(20,(ops.execute)(context,BASE+8192,20,3,&mut completion),INVALID);
    check!(21,(ops.unbind)(context,alternate.token,BASE+4096,4096),OK);
    check!(22,(ops.unbind)(context,batch.token,BASE+8192,4096),OK);
    check!(23,(ops.release)(context,alternate.token),OK);
    check!(24,(ops.release)(context,batch.token),OK);
    check!(25,(ops.zero_range)(context,BASE,BYTES,false),OK);
    provider.finish()
}

/// Serialize application workers' physical callbacks on the PCI device home.
/// The C dispatcher parks each caller until its stack-owned request completes.
pub struct Home(*mut c_void);
unsafe extern "C" {
    fn aluminos_nvk_dispatch_create(context:*mut c_void)->*mut c_void;
    fn aluminos_nvk_dispatch_call(dispatch:*mut c_void,invoke:unsafe extern "C" fn(*mut c_void,*mut c_void)->i32,argument:*mut c_void)->i32;
    fn aluminos_nvk_dispatch_destroy(dispatch:*mut c_void);
    fn aluminos_nvk_dispatch_finish()->bool;
}

impl Home {
    pub fn new(provider:&mut Provider<'_>)->Self {
        let dispatch=unsafe{aluminos_nvk_dispatch_create(core::ptr::from_mut(provider).cast())};
        assert!(!dispatch.is_null(),"Intel GPU home dispatcher");
        Self(dispatch)
    }
    pub fn context(&self)->*mut c_void {self.0}
    pub fn finish(self) {
        unsafe{aluminos_nvk_dispatch_destroy(self.0);}
        assert!(unsafe{aluminos_nvk_dispatch_finish()},"Intel GPU home retirement");
    }
}

pub(crate) unsafe fn on_home<F:FnOnce(*mut c_void)->i32>(dispatch:*mut c_void,call:F)->i32 {
    unsafe extern "C" fn invoke<F:FnOnce(*mut c_void)->i32>(provider:*mut c_void,arg:*mut c_void)->i32 {
        // The dispatcher invokes exactly once and joins before returning.
        unsafe{(*arg.cast::<Option<F>>()).take().expect("pending device call")(provider)}
    }
    let mut request=Some(call);
    let result=unsafe{aluminos_nvk_dispatch_call(dispatch,invoke::<F>,core::ptr::from_mut(&mut request).cast())};
    if result<0 {LOST} else {result}
}

// Mesa holds its owner lock until this callback returns. The submitting
// thread keeps all allocation bindings alive while the device home is free
// to service display flips. An IRQ wake alone never completes the callback.
unsafe extern "C" fn execute_on_home(dispatch:*mut c_void,address:u64,bytes:u64,sequence:u64,out:*mut Completion)->i32 {
    #[cfg(feature="native-smp")]
    {
        let mut wait=None;
        let status=unsafe {on_home(dispatch,|context|{
            let p=&*context.cast::<Provider<'_>>();
            if let Some(registration)=&p.interrupts {
                let event=registration.interrupt_event();
                let observed=event.snapshot();
                wait=Some((event,observed,p.host.now_ns().saturating_add(1_000_000_000)));
            }
            let status=execute_engine(context,address,bytes,sequence,out,false,wait.is_some());
            if status==OK && wait.is_some(){(&mut *context.cast::<Provider<'_>>()).boost_wait(status)}else{status}
        })};
        if status!=OK{return status;}
        if let Some((event,observed,deadline))=wait {
            event.wait(observed,deadline);
            return unsafe {on_home(dispatch,|context|render_packet(&mut *context.cast::<Provider<'_>>(),None,false,out))};
        }
        OK
    }
    #[cfg(not(feature="native-smp"))]
    unsafe {on_home(dispatch,|p|execute(p,address,bytes,sequence,out))}
}

unsafe extern "C" fn submit_render(dispatch:*mut c_void,address:u64,bytes:u64,sequence:u64)->i32 {
    unsafe{on_home(dispatch,|p|execute_engine(p,address,bytes,sequence,core::ptr::null_mut(),false,true))}
}
unsafe extern "C" fn poll_render(dispatch:*mut c_void,receipt:u64,out:*mut Completion)->i32 {
    unsafe{on_home(dispatch,|context|{
        let p=&mut *context.cast::<Provider<'_>>();
        if p.memory.rcs_queue.pending_sequence().is_some() && p.memory.rcs_queue.prefix_sequence().is_some() {
            let status=render_packet(p,None,true,out);
            if status!=BUSY || (*out).sequence==0{return status;}
            if (*out).sequence==receipt{return BUSY;}
            out.write(Completion::default());
        }
        if let Some(first)=p.prefix_receipt {
            if p.base_sequence.checked_add(receipt)==Some(first) {
                match p.memory.fence.read_u64(64) {
                    Ok(value) if value==first=>{
                        out.write(Completion{sequence:receipt,irq_identity:0});
                        return BUSY;
                    }
                    Err(error)=>return p.fail(Error::Mapping(error)),
                    _=>{}
                }
                // Leave the terminal slot available for the next real batch.
                if p.memory.rcs_queue.prefix_sequence().is_some(){return BUSY;}
            }
        }
        render_packet(p,None,true,out)
    })}
}
unsafe extern "C" fn retire_render(dispatch:*mut c_void,target:u64,out:*mut Completion)->i32 {
    #[cfg(feature="native-smp")]
    {
        let mut wait=None;
        let status=unsafe{on_home(dispatch,|context|{
            let p=&mut *context.cast::<Provider<'_>>();
            if let Some(registration)=&p.interrupts {
                let event=registration.interrupt_event();
                let observed=event.snapshot();
                wait=Some((event,observed,p.host.now_ns().saturating_add(1_000_000_000)));
            }
            let status=render_packet(p,None,wait.is_some(),out);
            if status==BUSY && (*out).sequence==target{return OK;}
            let status=if status==BUSY && (*out).sequence!=0 {
                out.write(Completion::default());
                render_packet(p,None,wait.is_some(),out)
            }else{status};
            if status==BUSY && wait.is_some(){p.boost_wait(status)}else{status}
        })};
        if status!=BUSY{return status;}
        if let Some((event,observed,deadline))=wait {
            event.wait(observed,deadline);
        }
    }
    unsafe{on_home(dispatch,|context|{
        let p=&mut *context.cast::<Provider<'_>>();
        let status=render_packet(p,None,false,out);
        if status==BUSY && (*out).sequence==target{return OK;}
        if status==BUSY && (*out).sequence!=0{render_packet(p,None,false,out)}else{status}
    })}
}

macro_rules! home_operations {
    ($($name:ident($($arg:ident:$ty:ty),*)),*)=>{
        pub mod home {
            use super::*;
            $(unsafe extern "C" fn $name(dispatch:*mut c_void,$($arg:$ty),*)->i32 {
                unsafe{on_home(dispatch,|p|super::$name(p,$($arg),*))}
            })*
            pub const OPERATIONS:Operations=Operations{execute:execute_on_home,submit_render:Some(submit_render),retire_render:Some(retire_render),poll_render:Some(poll_render),$($name),*};
        }
    };
}
home_operations!(
    allocate(bytes:u64,pat:u8,out:*mut Allocation),release(token:u64),
    bind(token:u64,address:u64,bytes:u64,pat:u8),unbind(token:u64,address:u64,bytes:u64),
    zero_range(address:u64,bytes:u64,install:bool),
    execute_video(address:u64,bytes:u64,sequence:u64,out:*mut Completion)
);
