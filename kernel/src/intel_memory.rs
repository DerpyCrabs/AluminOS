//! Retained, admitted system RAM and boot GGTT for the selected Intel device.
#![deny(unsafe_op_in_unsafe_fn)]
use alloc::boxed::Box;
use aluminos_acpi::host::{Host,HostError,Width};
use crate::{dma,intel_ggtt as ggtt,intel_gt as gt};
use crate::intel_guc_boot as boot;
use crate::intel_guc_ct_setup as ct_setup;
use crate::intel_guc_upload::Bus;

pub struct Memory {
    pub domain: &'static dma::Domain<'static,'static>,
    pub scratch: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub firmware: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub signature: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ads: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub log: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub parameters:[u32;14],
    pub hwconfig:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub hwconfig_copy:Option<alloc::vec::Vec<u8>>,
    pub topology:Option<crate::intel_topology::Topology>,
    pub timestamp_frequency:u64,
    frames:&'static crate::frame_owner::Frames,
    ppgtt_staging:dma::CpuBuffer<'static,'static,'static,'static>,
    pub ppgtt:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub fence:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub completion:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub alternate:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub context:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub batch:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ring:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub lrca:u32,
    pub golden:dma::DeviceBuffer<'static,'static,'static,'static>,
    ppgtt_updates:crate::intel_ppgtt::Updates,
    rcs_queue:crate::intel_rcs::Queue,
    rcs_attempted:bool,
    rcs_registered:bool,
    scheduled:bool,
    executed:bool,
    retirement_attempted:bool,
    owner_disabled:Option<crate::intel_guc_transport::Reply>,
    hwsp:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ct:dma::DeviceBuffer<'static,'static,'static,'static>,
    ct_started:bool,
    ct_queue:Option<crate::intel_guc_ct::Queue>,
    pub ggtt_pending_reads:u32,
    pub geometry: ggtt::Geometry,
}

#[derive(Debug)]
pub enum Error {
    Io(HostError), Geometry{gmch:u16,bar:u64}, Platform(dma::Error), Domain(dma::Error),
    Mapping(dma::Error), Wake(gt::Error<Fault>), Firmware(crate::intel_guc_firmware::Error), Boot(boot::Error),
    Upload(crate::intel_guc_upload::Error<Fault>),
    Mmio(crate::intel_guc_mmio::Error<Fault>), HwconfigSize(u32),
    Hwconfig(crate::intel_hwconfig::Error),
    CtSetup(ct_setup::Error<crate::intel_guc_mmio::Error<Fault>>),
    Ct(crate::intel_guc_ct::Error<Fault>),
    Topology(crate::intel_topology::Error),
    Ppgtt(crate::intel_ppgtt::Error),
    Lrc(crate::intel_lrc::Error),
    Rcs(crate::intel_rcs::Failure),
    Owner{stage:u32,status:i32},
    Completion{expected:u32,low:u32,high:u32,batch:u32,context_tail:u32,ct_head:u32,ct_tail:u32,g2h:[u32;10],registers:[u32;8]},
    Irq(crate::intel_irq::Error<Fault>),
    IrqCount(u64),
}
impl From<HostError> for Error {fn from(e:HostError)->Self{Self::Io(e)}}
#[derive(Debug)]
pub enum Fault {
    Io(HostError), Readback{offset:u64,expected:u64,observed:u64},
    BootState{status:u32,dma:u32}, Layout(ggtt::Error), BusMaster(dma::Error),
    Wopcm{size:u32,offset:u32},
    ReadbackClock,
    Dma(dma::Error),
}
impl From<HostError> for Fault {fn from(e:HostError)->Self{Self::Io(e)}}

struct Registers<'a> {
    device: &'a crate::pci_device::Device<'a>,
    window: Option<crate::pci_device::Bar<'a>>,
    base:u64,
    pending_reads:u32,
    host: &'a crate::acpi_host::BootstrapHost,
}
impl<'a> Registers<'a> {
    fn window(&mut self,offset:u64)->Result<&mut crate::pci_device::Bar<'a>,HostError>{
        let base=offset&!65535;
        if self.window.is_none() || self.base!=base {
            // A BAR has one affine borrow. Rotate bounded windows rather than
            // aliasing registers/table or exceeding the host mapping journal.
            self.window.take();
            self.window=Some(self.device.bar_window(0,base,65536)?);
            self.base=base;
        }
        self.window.as_mut().ok_or(HostError::Denied)
    }
}
impl Bus for Registers<'_> {
    type Fault=Fault;
    fn read(&mut self,r:u32)->Result<u32,Fault>{Ok(self.window(r as u64)?.read32((r&65535) as usize)?)}
    fn write(&mut self,r:u32,v:u32)->Result<(),Fault>{Ok(self.window(r as u64)?.write32((r&65535) as usize,v)?)}
    fn publish(&mut self){crate::arch::dma::publish();}
    fn now_ns(&mut self)->u64{self.host.now_ns()}
    fn relax(&mut self){core::hint::spin_loop();}
}
impl ggtt::TableBus for Registers<'_> {
    type Fault=Fault;
    fn write_pte(&mut self,offset:u64,value:u64)->Result<(),Fault>{
        if offset<ggtt::TABLE_OFFSET{return Err(Fault::Io(HostError::Denied));}
        let relative=(offset&65535) as usize;
        let host=self.host;
        let table=self.window(offset)?;
        table.write64(relative,value)?;
        crate::arch::dma::publish();
        let retries=ggtt::await_readback(value,||table.read64(relative),||host.now_ns())
            .map_err(|error|match error {
                ggtt::ReadbackError::Io(error)=>Fault::Io(error),
                ggtt::ReadbackError::Clock=>Fault::ReadbackClock,
                ggtt::ReadbackError::Timeout{observed}=>Fault::Readback{offset,expected:value,observed},
            })?;
        self.pending_reads=self.pending_reads.saturating_add(retries);
        Ok(())
    }
    fn publish(&mut self){crate::arch::dma::publish();}
    fn invalidate_boot_guc(&mut self)->Result<(),Fault>{self.write(0xcee8,1)}
}

/// The returned owner is retained by the caller; errors retain any published
/// DMA allocation via DeviceBuffer's quarantine semantics. Bus mastering is
/// admitted only after FLR ownership, the DMA domain and reset/idle checks.
/// No queue or firmware upload is started here; failure cannot reclaim pages.
pub fn prepare(device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    interpreter:&'static aluminos_acpi::pci::Interpreter<'static>,
    frames:&'static crate::frame_owner::Frames,
    proof:&crate::boot_launch::VerifiedIntelGpu)->Result<Memory,Error> {
    let run=||->Result<Memory,Error>{
        if device.config_read(4,Width::U16)?&4!=0{return Err(Error::Io(HostError::Denied));}
        let gmch=device.config_read(0x50,Width::U16)? as u16;
        let bar=device.bar_bytes(0)?;
        let geometry=ggtt::Geometry::decode(gmch,bar).map_err(|_|Error::Geometry{gmch,bar})?;
        let platform=crate::board::dma::Platform::from_intel_contract(interpreter,proof)
            .map_err(Error::Platform)?;
        let domain=Box::leak(Box::new(dma::Domain::admit(device,platform).map_err(Error::Domain)?));
        let allocate_cpu=|count:u64|->Result<dma::CpuBuffer<'static,'static,'static,'static>,Error>{
            let pages=frames.allocate(count,1).map_err(|_|HostError::NoMemory)?;
            domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)
        };
        let allocate=|bytes:&[u8]|->Result<dma::DeviceBuffer<'static,'static,'static,'static>,Error>{
            let count=bytes.len().max(1).div_ceil(4096) as u64;
            let mut cpu=allocate_cpu(count)?;
            cpu.as_bytes_mut().fill(0);
            cpu.as_bytes_mut()[..bytes.len()].copy_from_slice(bytes);
            cpu.publish_nonsnooping().map_err(Error::Mapping)
        };
        let bytes=crate::intel_guc_firmware::pinned();
        let image=crate::intel_guc_firmware::inspect(bytes).map_err(Error::Firmware)?;
        let scratch=allocate(&[])?;
        let firmware=allocate(&bytes[image.upload])?;
        let signature=allocate(&bytes[image.signature])?;
        let (doorbells,gmd)={
            let registers=device.bar_window(0,0,65536)?;
            device.enable_memory()?;
            let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
            gt::with_forcewake(&mut bus,|bus|{
                let doorbells=((bus.read(0xd08).map_err(gt::Error::Io)?>>16)&255)+1;
                Ok((doorbells,bus.read(0xd8c).map_err(gt::Error::Io)?))
            }).map_err(Error::Wake)?
        };
        let size=boot::ads_bytes(image.private_bytes).map_err(Error::Boot)?;
        let mut cpu=allocate_cpu((size/4096) as u64)?;
        boot::initialize_ads(cpu.as_bytes_mut(),boot::ADS_BASE,image.private_bytes,doorbells).map_err(Error::Boot)?;
        boot::admit_rcs(cpu.as_bytes_mut(),boot::ADS_BASE,image.private_bytes,boot::GOLDEN_RCS).map_err(Error::Boot)?;
        let ads=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu=allocate_cpu((boot::GOLDEN_BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let golden=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu=allocate_cpu((boot::LOG_BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let log=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu=allocate_cpu((crate::intel_hwconfig::MAX_BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let hwconfig=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu=allocate_cpu((ct_setup::BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        // MTL's coherent cache level is PAT[3]. GuC CTB uses WB CPU memory
        // with GPU snooping, not cache-line invalidations of live descriptors.
        let ct=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        let completion=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        let alternate=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        let fence=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        for index in 0..3 {
            for (word,value) in crate::intel_lrc::store_batch(0x100008,0xba7c0001+index as u32)
                .map_err(Error::Lrc)?.iter().enumerate(){
                let offset=index*64+word*4;
                cpu.as_bytes_mut()[offset..offset+4].copy_from_slice(&value.to_le_bytes());
            }
        }
        let batch=cpu.publish();
        // Space for ANV's 8-GiB zero heap plus disjoint BO page tables.
        let ppgtt_staging=allocate_cpu(8192)?;
        let mut cpu=allocate_cpu(8192)?;
        let root=cpu.address().get();
        crate::intel_ppgtt::build(cpu.as_bytes_mut(),root,&[
            crate::intel_ppgtt::Mapping{gpu:0x100000,dma:completion.address().get(),bytes:4096,writable:true,pat:3},
            crate::intel_ppgtt::Mapping{gpu:0x101000,dma:batch.address().get(),bytes:4096,writable:false,pat:3}
        ]).map_err(Error::Ppgtt)?;
        // Page-table walkers are distinct from CTB's snooping traffic. Clean
        // the CPU-owned tree before retention; no live PPGTT edits occur here.
        let ppgtt=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu=allocate_cpu((crate::intel_lrc::RING_BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let ring=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        let hwsp=cpu.publish();
        let mut cpu=allocate_cpu((crate::intel_lrc::BYTES/4096) as u64)?;
        let lrca=crate::intel_lrc::initialize(cpu.as_bytes_mut(),crate::intel_lrc::GGTT,
            crate::intel_lrc::RING_GGTT,crate::intel_lrc::RING_BYTES,root,
            (gmd>>22) as u16,((gmd>>14)&255) as u8).map_err(Error::Lrc)?;
        let context=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let parameters=boot::parameters(boot::ADS_BASE,size,boot::LOG_BASE,
            (device.config_read(0,Width::U32)?>>16) as u16,
            device.config_read(8,Width::U32)? as u8).map_err(Error::Boot)?;
        Ok(Memory{domain,scratch,firmware,signature,ads,log,parameters,hwconfig,hwconfig_copy:None,topology:None,timestamp_frequency:0,
            frames,ppgtt_staging,ppgtt,completion,alternate,fence,context,ring,batch,lrca,golden,hwsp,ppgtt_updates:crate::intel_ppgtt::Updates::default(),rcs_queue:crate::intel_rcs::Queue::default(),rcs_attempted:false,rcs_registered:false,scheduled:false,executed:false,retirement_attempted:false,owner_disabled:None,ct,ct_started:false,ct_queue:None,ggtt_pending_reads:0,geometry})
    };
    let mut memory=run()?;
    let registers=device.bar_window(0,0,65536)?;
    device.enable_memory()?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    gt::with_forcewake(&mut bus,|bus|{
        // Firmware must still be reset and its upload engine idle.
        let status=bus.read(0xc000).map_err(gt::Error::Io)?;
        let dma=bus.read(0xc314).map_err(gt::Error::Io)?;
        if status&1==0 || dma&1!=0 {
            return Err(gt::Error::Io(Fault::BootState{status,dma}));
        }
        gt::setup_pat(bus)?;
        gt::setup_mocs(bus)?;
        memory.scratch.before_doorbell();
        // GGTT aperture accesses reach stolen system memory through the GPU.
        // Match i915's pci_set_master-before-GGTT-population ordering, through
        // our authenticated domain rather than raw PCI configuration writes.
        memory.domain.enable_bus_master().map_err(|e|gt::Error::Io(Fault::BusMaster(e)))?;
        let mappings=[
            ggtt::Mapping{gpu:0x07400000,dma:memory.fence.address().get(),bytes:4096,pat:3},
            ggtt::Mapping{gpu:0x07300000,dma:memory.hwsp.address().get(),bytes:4096,pat:3},
            ggtt::Mapping{gpu:0x0200_0000,dma:memory.firmware.address().get(),bytes:memory.firmware.len() as u64,pat:2},
            ggtt::Mapping{gpu:0x0210_0000,dma:memory.signature.address().get(),bytes:memory.signature.len() as u64,pat:2},
            ggtt::Mapping{gpu:boot::ADS_BASE,dma:memory.ads.address().get(),bytes:memory.ads.len() as u64,pat:2},
            ggtt::Mapping{gpu:boot::LOG_BASE,dma:memory.log.address().get(),bytes:memory.log.len() as u64,pat:2},
            ggtt::Mapping{gpu:crate::intel_hwconfig::GGTT,dma:memory.hwconfig.address().get(),bytes:memory.hwconfig.len() as u64,pat:2},
            ggtt::Mapping{gpu:ct_setup::GGTT,dma:memory.ct.address().get(),bytes:memory.ct.len() as u64,pat:3},
            ggtt::Mapping{gpu:crate::intel_lrc::GGTT,dma:memory.context.address().get(),bytes:memory.context.len() as u64,pat:3},
            ggtt::Mapping{gpu:crate::intel_lrc::RING_GGTT,dma:memory.ring.address().get(),bytes:memory.ring.len() as u64,pat:3},
            ggtt::Mapping{gpu:boot::GOLDEN_RCS,dma:memory.golden.address().get(),bytes:memory.golden.len() as u64,pat:2},
        ];
        ggtt::install_boot(bus,memory.geometry,memory.scratch.address().get(),2,&mappings)
            .map_err(|error|gt::Error::Io(match error {
                ggtt::InstallError::Io(error)=>error,
                ggtt::InstallError::Layout(error)=>Fault::Layout(error),
            }))?;
        bus.write(0xc180,0).map_err(gt::Error::Io)?;
        for (index,value) in memory.parameters.iter().enumerate(){
            let offset=0xc184+index as u32*4;
            bus.write(offset,*value).map_err(gt::Error::Io)?;
            let observed=bus.read(offset).map_err(gt::Error::Io)?;
            if observed!=*value {return Err(gt::Error::Io(Fault::Readback{
                offset:offset as u64,expected:*value as u64,observed:observed as u64}));}
        }
        Ok(())
    }).map_err(Error::Wake)?;
    memory.ggtt_pending_reads=bus.pending_reads;
    if device.config_read(4,Width::U16)?&7!=6 {
        return Err(Error::Io(HostError::Denied));
    }
    Ok(memory)
}

/// Boot the authenticated firmware from the retained discovery mappings. This
/// establishes neither engine submission nor permission to reclaim backing.
pub fn boot(memory:&Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<u32,Error>{
    if !memory.domain.belongs_to(device){return Err(Error::Io(HostError::Denied));}
    if device.config_read(4,Width::U16)?&7!=6{return Err(Error::Io(HostError::Denied));}
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    let mut uploaded=None;
    gt::with_forcewake(&mut bus,|bus|{
        let size=bus.read(0xc050).map_err(gt::Error::Io)?;
        let offset=bus.read(0xc340).map_err(gt::Error::Io)?;
        // These locked fields survive FLR on the qualified device. Do not
        // overwrite a lock or guess a different WOPCM/host-firmware layout.
        if size!=0xd0001 || offset!=0x200003 {
            return Err(gt::Error::Io(Fault::Wopcm{size,offset}));
        }
        memory.firmware.before_doorbell();
        memory.signature.before_doorbell();
        memory.ads.before_doorbell();
        memory.log.before_doorbell();
        uploaded=Some(crate::intel_guc_upload::transfer(bus,crate::intel_guc_firmware::pinned(),
            crate::intel_guc_upload::Location{code:0x0200_0000,signature:0x0210_0000,wopcm_bytes:0xd0000}));
        Ok(())
    }).map_err(Error::Wake)?;
    uploaded.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Upload)
}

/// GET_HWCONFIG with zero destination/size returns the required byte count;
/// then copy into the dedicated buffer and validate an owned CPU snapshot.
pub fn read_hwconfig(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<crate::intel_hwconfig::Summary,Error>{
    if !memory.domain.belongs_to(device){return Err(Error::Io(HostError::Denied));}
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    let mut reply=None;
    gt::with_forcewake(&mut bus,|bus|{
        reply=Some(crate::intel_guc_mmio::request(bus,&[0x4100,0,0,0]));
        Ok(())
    }).map_err(Error::Wake)?;
    let size=reply.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Mmio)?;
    if size==0 || size%4!=0 || size>65536{return Err(Error::HwconfigSize(size));}
    memory.hwconfig.before_doorbell();
    let mut copied=None;
    gt::with_forcewake(&mut bus,|bus|{
        copied=Some(crate::intel_guc_mmio::request(bus,&[0x4100,crate::intel_hwconfig::GGTT as u32,0,size]));
        Ok(())
    }).map_err(Error::Wake)?;
    copied.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Mmio)?;
    let mut bytes=alloc::vec![0;size as usize];
    // SAFETY: serialized GET_HWCONFIG success completes the GuC copy. This
    // dedicated allocation has no other protocol use or active request, and
    // no CPU has modified it since publication. The output Vec is separate.
    unsafe{memory.hwconfig.read_owned_nonsnooping(0,&mut bytes)}.map_err(Error::Mapping)?;
    let summary=crate::intel_hwconfig::inspect(&bytes).map_err(Error::Hwconfig)?;
    memory.hwconfig_copy=Some(bytes);
    let raw=gt::with_forcewake(&mut bus,|bus|{
        Ok(crate::intel_topology::Raw{
            gmd:bus.read(0xd8c).map_err(gt::Error::Io)?,
            geometry:bus.read(0x913c).map_err(gt::Error::Io)?,
            compute:bus.read(0x9144).map_err(gt::Error::Io)?,
            eu:bus.read(0x9134).map_err(gt::Error::Io)?,
        })
    }).map_err(Error::Wake)?;
    memory.topology=Some(crate::intel_topology::inspect(0x7d51,raw,summary).map_err(Error::Topology)?);
    memory.timestamp_frequency=gt::with_forcewake(&mut bus,gt::timestamp_frequency).map_err(Error::Wake)?;
    Ok(summary)
}

/// One-shot registration. Even a partial registration consumes this attempt;
/// uncertain device ownership requires reset, never in-place reinitialization.
pub fn enable_ct(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<(),Error>{
    if !memory.domain.belongs_to(device) || memory.ct_started || memory.hwconfig_copy.is_none(){
        return Err(Error::Io(HostError::Denied));
    }
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    memory.ct_started=true;
    memory.ct.before_doorbell();
    let mut reply=None;
    gt::with_forcewake(&mut bus,|bus|{
        reply=Some(ct_setup::enable(ct_setup::GGTT,memory.ct.len(),
            |words|crate::intel_guc_mmio::request(bus,words)));
        Ok(())
    }).map_err(Error::Wake)?;
    reply.ok_or(Error::Io(HostError::Denied))?.map_err(Error::CtSetup)?;
    memory.ct_queue=Some(crate::intel_guc_ct::Queue::registered());
    Ok(())
}

struct CtIo<'a,'r>{memory:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,registers:&'a mut Registers<'r>}
impl crate::intel_guc_ct::Io for CtIo<'_,'_>{
    type Error=Fault;
    fn read(&mut self,offset:usize)->Result<u32,Fault>{
        // SAFETY: sole CT owner, PAT[3] coherent RAM. Protocol engine reads
        // shared descriptor fields or G2H words before releasing their head.
        unsafe{self.memory.read_u32(offset)}.map_err(Fault::Dma)
    }
    fn write(&mut self,offset:usize,value:u32)->Result<(),Fault>{
        // SAFETY: engine writes only unsubmitted H2G words, CPU-owned H2G
        // tail and G2H head. GuC never writes these fields.
        unsafe{self.memory.write_u32(offset,value)}.map_err(Fault::Dma)
    }
    fn publish(&mut self){crate::arch::dma::publish();}
    fn notify(&mut self)->Result<(),Fault>{self.memory.before_doorbell();self.registers.write(0x1901f0,1)}
    fn now_ns(&mut self)->u64{self.registers.now_ns()}
    fn relax(&mut self){core::hint::spin_loop();}
}

// Construct only under the sole queue owner's borrow, after GPU retirement.
// No other context may reference these tables; all payload backing is retained.
struct PpgttIo<'a,'r>{
    tables:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    ct:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    queue:&'a mut crate::intel_guc_ct::Queue,
    registers:&'a mut Registers<'r>,
    send:&'a mut [u32],recv:&'a mut [u32],out:&'a mut [u32],
    already_disabled:bool,
}
impl crate::intel_ppgtt::UpdateIo for PpgttIo<'_,'_>{
    type Error=Error;
    type Disabled=Option<crate::intel_guc_transport::Reply>;
    type Invalidated=(u32,crate::intel_guc_transport::Reply);
    fn disable(&mut self)->Result<Self::Disabled,Error>{
        if self.already_disabled{return Ok(None);}
        let mut result=None;
        gt::with_forcewake(self.registers,|registers|{
            let mut io=CtIo{memory:self.ct,registers};
            result=Some(self.queue.disable(&mut io,1,self.send,self.recv,self.out));
            Ok(())
        }).map_err(Error::Wake)?;
        result.ok_or(Error::Io(HostError::Denied))?.map(Some).map_err(Error::Ct)
    }
    fn publish(&mut self,tables:&[u8])->Result<(),Error>{
        if tables.len()!=self.tables.len(){return Err(Error::Io(HostError::Denied));}
        // SAFETY: Updates invokes this only after acknowledged context disable;
        // the sole context retired and no concurrent submitter owns the queue.
        unsafe{self.tables.write_owned_nonsnooping(0,tables)}.map_err(Error::Mapping)
    }
    fn invalidate(&mut self)->Result<Self::Invalidated,Error>{
        let mut result=None;
        gt::with_forcewake(self.registers,|registers|{
            let mut io=CtIo{memory:self.ct,registers};
            result=Some(self.queue.invalidate_engines(&mut io,self.send,self.recv,self.out));
            Ok(())
        }).map_err(Error::Wake)?;
        result.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)
    }
}

/// Exercise real CTB completion with an unregistered context. GuC must reject
/// it; this never constructs an engine context or submits a GPU batch.
pub fn probe_ct(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<crate::intel_guc_transport::Reply,Error>{
    request_ct(memory,device,host,0x1000,&[0x12345678])
}

pub fn register_rcs(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<crate::intel_guc_transport::Reply,Error>{
    if memory.rcs_attempted || memory.topology.is_none(){return Err(Error::Io(HostError::Denied));}
    let payload=crate::intel_lrc::registration(1,memory.lrca).map_err(Error::Lrc)?;
    memory.rcs_attempted=true;
    memory.context.before_doorbell();memory.ring.before_doorbell();memory.ppgtt.before_doorbell();
    let reply=request_ct(memory,device,host,0x4502,&payload)?;
    memory.rcs_registered=reply.kind==crate::intel_guc_transport::ReplyKind::Success && reply.data==0 && reply.words==2;
    Ok(reply)
}

fn request_ct(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,action:u16,payload:&[u32])->Result<crate::intel_guc_transport::Reply,Error>{
    if !memory.domain.belongs_to(device){return Err(Error::Io(HostError::Denied));}
    let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    let mut send=alloc::vec![0;ct_setup::H2G_BYTES/4];
    let mut recv=alloc::vec![0;ct_setup::G2H_BYTES/4];
    let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
    let mut result=None;
    gt::with_forcewake(&mut bus,|bus|{
        let mut io=CtIo{memory:&mut memory.ct,registers:bus};
        result=Some(queue.request(&mut io,action,payload,&mut send,&mut recv,&mut out));
        Ok(())
    }).map_err(Error::Wake)?;
    result.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)
}

#[derive(Debug)]
pub struct Execution {
    pub scheduled:crate::intel_guc_transport::Reply,
    pub low:u32,
    pub high:u32,
    pub log_pending:bool,
    pub irq_count:u64,
    pub irq_identity:u32,
    pub repeated:[Receipt;2],
    pub first_batch:u32,
    pub stream:StreamReceipt,
}
#[derive(Debug,Default)]
pub struct StreamReceipt{pub count:u32,pub sequence:u64,pub tail:u32,pub wraps:u32}
#[derive(Debug,Clone,Copy,Default)]
pub struct Receipt{pub value:u32,pub high:u32,pub irq_count:u64,pub identity:u32,pub tail:u32,pub batch_value:u32,
    pub tlb:Option<(u32,crate::intel_guc_transport::Reply)>,pub old_value:u32,
    pub disabled:Option<crate::intel_guc_transport::Reply>,pub resumed:Option<crate::intel_guc_transport::Reply>}

struct RcsIo<'a,'r>{
    ring:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    context:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    fence:&'a dma::DeviceBuffer<'static,'static,'static,'static>,
    hwsp:&'a dma::DeviceBuffer<'static,'static,'static,'static>,
    ct:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    queue:&'a mut crate::intel_guc_ct::Queue,
    registers:&'a mut Registers<'r>,route:&'a crate::pci_device::MsiRoute,
    send:&'a mut [u32],recv:&'a mut [u32],out:&'a mut [u32],
    first:bool,resume:bool,
}
impl crate::intel_rcs::Io for RcsIo<'_,'_>{
    type Error=Error;
    type Scheduled=Option<crate::intel_guc_transport::Reply>;
    fn publish(&mut self,packet:&crate::intel_rcs::Packet)->Result<(),Error>{
        for at in packet.padding.clone().step_by(4){
            // SAFETY: queue reserves only free slots, retaining the preceding
            // packet in full even after its payload fence has completed.
            unsafe{self.ring.write_u32(at,0)}.map_err(Error::Mapping)?;
        }
        for (word,value) in packet.words.iter().enumerate(){
            // SAFETY: same exclusive reservation; packet never straddles wrap.
            unsafe{self.ring.write_u32(packet.start+word*4,*value)}.map_err(Error::Mapping)?;
        }
        self.ring.before_doorbell();
        crate::intel_irq::arm(self.registers).map_err(Error::Irq)?;
        // SAFETY: CPU-owned GuC tail field, written after ring publication.
        unsafe{self.context.write_u32(4096+7*4,packet.tail)}.map_err(Error::Mapping)?;
        self.context.before_doorbell();
        Ok(())
    }
    fn kick(&mut self)->Result<Self::Scheduled,Error>{
        let mut result=None;
        gt::with_forcewake(self.registers,|registers|{
            if self.first{self.hwsp.before_doorbell();gt::start_rcs(registers,0x07300000)?;}
            let mut io=CtIo{memory:self.ct,registers};
            result=Some(if self.resume {
                self.queue.schedule(&mut io,1,self.send,self.recv,self.out).map(Some)
            }else{self.queue.submit(&mut io,1,self.send).map(|()|None)});
            Ok(())
        }).map_err(Error::Wake)?;
        result.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)
    }
    fn fence(&mut self)->Result<u64,Error>{
        // SAFETY: aligned coherent PAT[3] status page, written only by GPU.
        unsafe{self.fence.read_u64(0)}.map_err(Error::Mapping)
    }
    fn irq_count(&mut self)->u64{self.route.binding.count()}
    fn acknowledge(&mut self)->Result<u32,Error>{
        crate::intel_irq::acknowledge(self.registers).map_err(Error::Irq)
    }
    fn now_ns(&mut self)->u64{self.registers.now_ns()}
    fn relax(&mut self){core::hint::spin_loop();}
}

/// Diagnostic payloads exercise the arbitrary-batch queue for the ANV backend.
/// All backing is retained on failure; target markers are checked separately
/// from the generic queue's completion and interrupt protocol.
pub fn execute_rcs(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<Execution,Error>{
    if !memory.domain.belongs_to(device) || !memory.rcs_registered || memory.scheduled {
        return Err(Error::Io(HostError::Denied));
    }
    memory.scheduled=true;
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    let mut send=alloc::vec![0;ct_setup::H2G_BYTES/4];
    let mut recv=alloc::vec![0;ct_setup::G2H_BYTES/4];
    let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
    let route=device.enable_msi(memory.domain)?;
    let execution=(||{
        let mut receipts=[Receipt::default();3];let mut first_schedule=None;
        for index in 0..3 {
            let mut tlb=None;let mut disabled=None;
            if index>0 {
                let target=if index==1{memory.alternate.address()}else{memory.completion.address()};
                let root=memory.ppgtt.address().get();
                let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
                let mut updater=PpgttIo{tables:&mut memory.ppgtt,ct:&mut memory.ct,
                    queue,registers:&mut bus,send:&mut send,recv:&mut recv,out:&mut out,already_disabled:false};
                let (disable_reply,invalidated)=memory.ppgtt_updates.replace(&mut updater,
                    memory.ppgtt_staging.as_bytes_mut(),root,&[
                        crate::intel_ppgtt::Mapping{gpu:0x100000,dma:target.get(),bytes:4096,writable:true,pat:3},
                        crate::intel_ppgtt::Mapping{gpu:0x101000,dma:memory.batch.address().get(),bytes:4096,writable:false,pat:3},
                    ],None).map_err(|error|match error {
                        crate::intel_ppgtt::UpdateError::Lost=>Error::Io(HostError::Denied),
                        crate::intel_ppgtt::UpdateError::Build(error)=>Error::Ppgtt(error),
                        crate::intel_ppgtt::UpdateError::Io(error)=>error,
                    })?;
                tlb=Some(invalidated);disabled=disable_reply;
            }
            memory.batch.before_doorbell();
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut io=RcsIo{ring:&mut memory.ring,context:&mut memory.context,
                fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,
                registers:&mut bus,route:&route,send:&mut send,recv:&mut recv,out:&mut out,
                first:index==0,resume:true};
            let value=0x51c0ffee+index as u64;
            let result=memory.rcs_queue.execute(&mut io,0x101000+index as u64*64,0x07400000,value);
            let completed=match result {
                Ok(receipt)=>receipt,
                Err(crate::intel_rcs::Error::Io(error))=>return Err(error),
                Err(crate::intel_rcs::Error::Protocol(crate::intel_rcs::Failure::Timeout{fence,..}))=>{
                    return Err(completion_snapshot(memory,&mut bus,value as u32,fence as u32,(fence>>32) as u32,0)?);
                },
                Err(crate::intel_rcs::Error::Protocol(error))=>return Err(Error::Rcs(error)),
            };
            let target=if index==1{&memory.alternate}else{&memory.completion};
            // SAFETY: queue proved cache retirement, fence and RCS interrupt.
            let batch_value=unsafe{target.read_u32(8)}.map_err(Error::Mapping)?;
            let old_value=if index>0 {
                let old=if index==1{&memory.completion}else{&memory.alternate};
                // SAFETY: retained coherent backing removed from this PPGTT.
                unsafe{old.read_u32(8)}.map_err(Error::Mapping)?
            }else{0};
            if batch_value!=0xba7c0001+index as u32 || (index>0 && old_value!=0xba7c0000+index as u32){
                return Err(Error::Io(HostError::Denied));
            }
            if index==0{first_schedule=completed.scheduled;}
            receipts[index]=Receipt{value:completed.sequence as u32,high:(completed.sequence>>32) as u32,
                irq_count:1,identity:completed.identity,tail:completed.tail,batch_value,tlb,old_value,disabled,
                resumed:if index>0{completed.scheduled}else{None}};
        }
        // Exercise FAST kicks, a physical ring wrap and the high fence dword.
        // The root remains the third immutable batch; only GPU writes status.
        let mut stream=StreamReceipt{tail:receipts[2].tail,..Default::default()};
        for index in 0..40 {
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut io=RcsIo{ring:&mut memory.ring,context:&mut memory.context,
                fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,
                registers:&mut bus,route:&route,send:&mut send,recv:&mut recv,out:&mut out,
                first:false,resume:false};
            let sequence=(1u64<<32)+index+1;
            let receipt=memory.rcs_queue.execute(&mut io,0x101080,0x07400000,sequence)
                .map_err(|error|match error {
                    crate::intel_rcs::Error::Io(error)=>error,
                    crate::intel_rcs::Error::Protocol(error)=>Error::Rcs(error),
                })?;
            if receipt.tail<stream.tail{stream.wraps+=1;}
            stream.count+=1;stream.sequence=receipt.sequence;stream.tail=receipt.tail;
            // SAFETY: exact GPU fence/IRQ retired this batch and its caches.
            let observed=unsafe{memory.completion.read_u32(8)}.map_err(Error::Mapping)?;
            if observed!=0xba7c0003{return Err(Error::Io(HostError::Denied));}
        }
        Ok(Execution{scheduled:first_schedule.ok_or(Error::Io(HostError::Denied))?,
            low:receipts[0].value,high:receipts[0].high,
            log_pending:memory.ct_queue.as_ref().ok_or(Error::Io(HostError::Denied))?.log_pending(),
            irq_count:receipts[0].irq_count,irq_identity:receipts[0].identity,
            repeated:[receipts[1],receipts[2]],first_batch:receipts[0].batch_value,stream})
    })();
    let masked=crate::intel_irq::mask(&mut bus).map_err(Error::Irq);
    let disabled=device.disable_msi(route).map_err(Error::Io);
    let result=execution?;masked?;disabled?;memory.executed=true;Ok(result)
}

fn completion_snapshot(memory:&Memory,bus:&mut Registers<'_>,value:u32,low:u32,high:u32,batch_value:u32)->Result<Error,Error>{
                let registers=gt::with_forcewake(bus,|bus|{
                    let mut values=[0;8];
                    for (index,register) in [0x2034,0x2030,0x2074,0x205c,0x2064,0x2068,0x2140,0x2110].into_iter().enumerate(){
                        values[index]=bus.read(register).map_err(gt::Error::Io)?;
                    }
                    Ok(values)
                }).map_err(Error::Wake)?;
                // SAFETY: coherent volatile snapshots of protocol fields; no
                // memory is modified or reclaimed by this failure diagnostic.
                let context_tail=unsafe{memory.context.read_u32(4096+7*4)}.map_err(Error::Mapping)?;
                let ct_head=unsafe{memory.ct.read_u32(ct_setup::H2G_DESCRIPTOR)}.map_err(Error::Mapping)?;
                let ct_tail=unsafe{memory.ct.read_u32(ct_setup::H2G_DESCRIPTOR+4)}.map_err(Error::Mapping)?;
                let mut g2h=[0;10];
                g2h[0]=unsafe{memory.ct.read_u32(ct_setup::G2H_DESCRIPTOR)}.map_err(Error::Mapping)?;
                g2h[1]=unsafe{memory.ct.read_u32(ct_setup::G2H_DESCRIPTOR+4)}.map_err(Error::Mapping)?;
                if g2h[0]<4096 && g2h[1]<4096 {
                    let count=((g2h[1]+4096-g2h[0])%4096).min(8);
                    for index in 0..count as usize {
                        let slot=(g2h[0] as usize+index)%4096;
                        g2h[index+2]=unsafe{memory.ct.read_u32(ct_setup::G2H_RING+slot*4)}.map_err(Error::Mapping)?;
                    }
                }
                Ok(Error::Completion{expected:value,low,high,batch:batch_value,context_tail,ct_head,ct_tail,g2h,registers})
}

/// Retire the single diagnostic context after its completed command and IRQ.
/// This is not a reset receipt: GuC/CTB and all backing stay retained.
pub fn retire_rcs(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<[crate::intel_guc_transport::Reply;2],Error>{
    if !memory.domain.belongs_to(device) || !memory.executed || !memory.rcs_registered || memory.retirement_attempted {
        return Err(Error::Io(HostError::Denied));
    }
    memory.retirement_attempted=true;
    let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
    let registers=device.bar_window(0,0,65536)?;
    let mut bus=Registers{device,window:Some(registers),base:0,pending_reads:0,host};
    let mut send=alloc::vec![0;ct_setup::H2G_BYTES/4];
    let mut recv=alloc::vec![0;ct_setup::G2H_BYTES/4];
    let mut out=[0;crate::intel_guc_transport::MAX_MESSAGE_WORDS];
    let mut result=None;
    gt::with_forcewake(&mut bus,|bus|{
        let mut io=CtIo{memory:&mut memory.ct,registers:bus};
        result=Some((||{
            let disabled=match memory.owner_disabled.take(){Some(reply)=>reply,None=>queue.disable(&mut io,1,&mut send,&mut recv,&mut out)?};
            let retired=queue.deregister(&mut io,1,&mut send,&mut recv,&mut out)?;
            Ok([disabled,retired])
        })());
        Ok(())
    }).map_err(Error::Wake)?;
    let replies=result.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)?;
    memory.rcs_registered=false;
    Ok(replies)
}

#[path="intel_owner.rs"]
pub mod owner;

/// Selected hardware retained across boot into the ordinary native runtime.
pub struct Retained{pub memory:Memory,pub device:&'static crate::pci_device::Device<'static>,pub host:&'static crate::acpi_host::BootstrapHost}
