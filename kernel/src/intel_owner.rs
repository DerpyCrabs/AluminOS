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
    pub allocate:unsafe extern "C" fn(*mut c_void,u64,*mut Allocation)->i32,
    pub release:unsafe extern "C" fn(*mut c_void,u64)->i32,
    pub bind:unsafe extern "C" fn(*mut c_void,u64,u64,u64,u8)->i32,
    pub unbind:unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32,
    pub execute:unsafe extern "C" fn(*mut c_void,u64,u64,u64,*mut Completion)->i32,
    pub zero_range:unsafe extern "C" fn(*mut c_void,u64,u64,bool)->i32,
}
const _:()={
    assert!(core::mem::size_of::<Allocation>()==24);
    assert!(core::mem::offset_of!(Allocation,cpu)==16);
    assert!(core::mem::size_of::<Completion>()==16);
    assert!(core::mem::offset_of!(Completion,irq_identity)==8);
    assert!(core::mem::size_of::<Operations>()==48);
    assert!(core::mem::offset_of!(Operations,zero_range)==40);
};
pub const OPERATIONS:Operations=Operations{allocate,release,bind,unbind,execute,zero_range};
struct Record{token:u64,buffer:Buffer,address:Option<u64>}
pub struct Provider<'a>{
    memory:&'a mut Memory,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    route:Option<crate::pci_device::MsiRoute>,
    records:Vec<Record>,next_token:u64,
    zero_page:Option<Buffer>,zero:Option<crate::intel_ppgtt::ZeroRange>,
    base_sequence:u64,client_sequence:u64,disabled:bool,lost:bool,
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
        Ok(Self{memory,device,host,route:Some(route),records:Vec::new(),next_token:1,
            zero_page:Some(zero.publish()),zero:None,base_sequence,client_sequence:0,
            disabled,lost:false,error:None})
    }
    fn fail(&mut self,error:Error)->i32{self.lost=true;self.memory.executed=false;self.error=Some(error);LOST}
    fn mappings(&self,change:Option<(u64,Option<u64>)>)->Result<Vec<crate::intel_ppgtt::Mapping>,i32>{
        let mut mappings=Vec::new();mappings.try_reserve(self.records.len()).map_err(|_|NOMEM)?;
        for record in &self.records{
            let address=match change{Some((token,address)) if token==record.token=>address,_=>record.address};
            if let Some(gpu)=address{mappings.push(crate::intel_ppgtt::Mapping{
                gpu,dma:record.buffer.address().get(),bytes:record.buffer.len() as u64,writable:true,pat:3});}
        }
        Ok(mappings)
    }
    fn update(&mut self,mappings:&[crate::intel_ppgtt::Mapping],zero:Option<crate::intel_ppgtt::ZeroRange>)->i32{
        let result=(||{
            let memory=&mut self.memory;
            let registers=self.device.bar_window(0,0,65536)?;
            let mut bus=Registers{device:self.device,window:Some(registers),base:0,pending_reads:0,host:self.host};
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut send=alloc::vec![0;ct_setup::H2G_BYTES/4];let mut recv=alloc::vec![0;ct_setup::G2H_BYTES/4];
            let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
            let root=memory.ppgtt.address().get();
            let mut io=PpgttIo{tables:&mut memory.ppgtt,ct:&mut memory.ct,queue,registers:&mut bus,
                send:&mut send,recv:&mut recv,out:&mut out,already_disabled:self.disabled};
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
        self.cleanup_irq()?;
        // SAFETY: the zero reservation was removed with heavy invalidation;
        // no allocation or C mapping ever exposes the private zero page.
        if let Some(zero)=self.zero_page.take(){drop(unsafe{zero.reclaim_quiesced()});}
        Ok(())
    }
}
impl Drop for Provider<'_>{
    fn drop(&mut self){
        if self.cleanup_irq().is_err(){self.memory.executed=false;}
        // DeviceBuffer retains backing on every unfinished or failed path.
    }
}
// SAFETY of every callback: the C adapter lends this live provider exclusively,
// and output structures for this synchronous call. Returned CPU views are held
// until release and joined before execute/release; no callback may reenter it.
unsafe extern "C" fn allocate(context:*mut c_void,bytes:u64,out:*mut Allocation)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    if bytes==0 || bytes%4096!=0 || bytes>isize::MAX as u64{return INVALID;}
    if p.next_token==0{return NOMEM;}
    if p.records.try_reserve(1).is_err(){return NOMEM;}
    let pages=match p.memory.frames.allocate(bytes/4096,1){Ok(pages)=>pages,Err(_)=>return NOMEM};
    let mut cpu=match p.memory.domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1){Ok(cpu)=>cpu,Err(_)=>return INVALID};
    cpu.as_bytes_mut().fill(0);let pointer=cpu.as_bytes_mut().as_mut_ptr();
    let token=p.next_token;p.next_token=p.next_token.checked_add(1).unwrap_or(0);
    p.records.push(Record{token,buffer:cpu.publish(),address:None});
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
        p.records[index].address.is_some() || bytes!=p.records[index].buffer.len() as u64 || pat!=3{return INVALID;}
    let mappings=match p.mappings(Some((token,Some(address)))){Ok(m)=>m,Err(e)=>return e};
    let result=p.update(&mappings,p.zero);
    if result==OK{p.records[index].address=Some(address);}result
}
unsafe extern "C" fn unbind(context:*mut c_void,token:u64,address:u64,bytes:u64)->i32{
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    let Some(index)=p.records.iter().position(|r|r.token==token)else{return INVALID;};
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
    let p=unsafe{&mut *context.cast::<Provider<'_>>()};
    if p.lost{return LOST;}
    if address==0 || address%8!=0 || sequence==0 || sequence<=p.client_sequence || bytes==0 || bytes%4!=0{return INVALID;}
    if !p.records.iter().any(|r|r.address.is_some_and(|gpu|
        address>=gpu && address-gpu<r.buffer.len() as u64 && bytes<=r.buffer.len() as u64-(address-gpu))){return INVALID;}
    let Some(hardware_sequence)=p.base_sequence.checked_add(sequence)else{return p.fail(Error::Io(HostError::Denied));};
    p.client_sequence=sequence;
    let result=(||{
        let memory=&mut p.memory;
        let registers=p.device.bar_window(0,0,65536)?;
        let mut bus=Registers{device:p.device,window:Some(registers),base:0,pending_reads:0,host:p.host};
        let mut send=alloc::vec![0;ct_setup::H2G_BYTES/4];let mut recv=alloc::vec![0;ct_setup::G2H_BYTES/4];
        let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
        for record in &p.records{record.buffer.before_doorbell();}
        let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
        let mut io=RcsIo{ring:&mut memory.ring,context:&mut memory.context,
            fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,registers:&mut bus,
            route:p.route.as_ref().ok_or(Error::Io(HostError::Denied))?,send:&mut send,recv:&mut recv,out:&mut out,
            first:false,resume:p.disabled};
        memory.rcs_queue.execute(&mut io,address,0x07400000,hardware_sequence).map_err(|error|match error{
            crate::intel_rcs::Error::Io(e)=>e,crate::intel_rcs::Error::Protocol(e)=>Error::Rcs(e)})
    })();
    match result{
        Ok(receipt)=>{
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
    check!(2,(ops.allocate)(context,4096,&mut target),OK);
    check!(3,(ops.allocate)(context,4096,&mut batch),OK);
    check!(4,(ops.allocate)(context,4096,&mut alternate),OK);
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
