//! Retained, admitted system RAM and boot GGTT for the selected Intel device.
#![deny(unsafe_op_in_unsafe_fn)]
use alloc::boxed::Box;
use aluminos_acpi::host::{Host,HostError,Width};
use crate::{dma,intel_ggtt as ggtt,intel_gt as gt};
use crate::intel_guc_boot as boot;
use crate::intel_display_timing as display_timing;
use crate::intel_guc_ct_setup as ct_setup;
use crate::intel_guc_upload::Bus;

const MEDIA_ADS: u64 = 0x0a00_0000;
const MEDIA_GOLDEN: u64 = 0x0e01_0000;
const VCS_BATCH_OFFSET: usize = 192;
const VCS_RESULT_OFFSET: usize = 128;
const VCS_RESULT: u32 = 0x76637301;
const FENCE_GGTT: u32 = 0x07400000;
const VCS_FENCE: u64 = 0x0e05_0000;
const VCS_HWSP: u64 = 0x0e04_0000;
const VCS_CONTEXT: u64 = 0x0e02_0000;
const VCS_RING: u64 = 0x0e03_0000;
const SLPC_GGTT: u32 = 0x0220_0000;
const MEDIA_CT: u64 = 0x0e00_0000;
const MEDIA_LOG: u64 = 0x0d00_0000;

#[path="intel_leases.rs"]
mod leases;
use alloc::sync::Arc;
use leases::{RCS,VCS};
pub(crate) use leases::{Ledger,Flip};

pub struct Memory {
    ledger:Arc<Ledger>,
    boot_va:Option<crate::derpl_bridge::ImVa>,
    pub pci_id: u16,
    pub domain: &'static dma::Domain<'static,'static>,
    scanout: Option<Scanout>,
    cursor: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub scratch: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub firmware: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub signature: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ads: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub log: dma::DeviceBuffer<'static,'static,'static,'static>,
    pub parameters:[u32;14],
    slpc_range_mhz:(u32,u32),
    slpc: dma::DeviceBuffer<'static,'static,'static,'static>,
    media_ads: dma::DeviceBuffer<'static,'static,'static,'static>,
    media_golden: dma::DeviceBuffer<'static,'static,'static,'static>,
    vcs_fence: dma::DeviceBuffer<'static,'static,'static,'static>,
    vcs_hwsp: dma::DeviceBuffer<'static,'static,'static,'static>,
    vcs_context: dma::DeviceBuffer<'static,'static,'static,'static>,
    vcs_ring: dma::DeviceBuffer<'static,'static,'static,'static>,
    vcs_lrca: u32,
    vcs_tail: usize,
    vcs_sequence: u32,
    vcs_scheduled: bool,
    pub(super) media_queue: Option<crate::intel_guc_ct::Queue>,
    media_ct: dma::DeviceBuffer<'static,'static,'static,'static>,
    media_log: dma::DeviceBuffer<'static,'static,'static,'static>,
    media_parameters: [u32;14],
    pub hwconfig:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub hwconfig_copy:Option<alloc::vec::Vec<u8>>,
    pub topology:Option<crate::intel_topology::Topology>,
    pub timestamp_frequency:u64,
    frames:&'static crate::frame_owner::Frames,
    ppgtt_staging:dma::CpuBuffer<'static,'static,'static,'static>,
    pub ppgtt:dma::DeviceBuffer<'static,'static,'static,'static>,
    pml5:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub fence:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub completion:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub alternate:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub context:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub batch:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ring:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub lrca:u32,
    pub golden:dma::DeviceBuffer<'static,'static,'static,'static>,
    ppgtt_updates:crate::intel_ppgtt::Updates,
    rcs_queue:crate::intel_rcs::Queue<Option<crate::intel_guc_transport::Reply>>,
    rcs_attempted:bool,
    rcs_registered:bool,
    scheduled:bool,
    render_lost:bool,
    retirement_attempted:bool,
    owner_disabled:Option<crate::intel_guc_transport::Reply>,
    hwsp:dma::DeviceBuffer<'static,'static,'static,'static>,
    pub ct:dma::DeviceBuffer<'static,'static,'static,'static>,
    ct_started:bool,
    ct_queue:Option<crate::intel_guc_ct::Queue>,
    pub ggtt_pending_reads:u32,
    pub geometry: ggtt::Geometry,
}

impl Memory {
    pub(super) fn hw_ppgtt_root(&self) -> u64 {
        if crate::intel_gpu::is_panther_lake(self.pci_id) {
            self.pml5.address().get()
        } else {
            self.ppgtt.address().get()
        }
    }
}

#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
#[derive(Debug)]
pub enum Error {
    Io(HostError), Geometry{gmch:u16,bar:u64}, Platform(dma::Error), Domain(dma::Error),
    Mapping(dma::Error), Wake(gt::Error<Fault>), Firmware(crate::intel_guc_firmware::Error), Boot(boot::Error),
    Upload(crate::intel_guc_upload::Error<Fault>),
    Mmio(crate::intel_guc_mmio::Error<Fault>), HwconfigSize(u32),
    Hwconfig(crate::intel_hwconfig::Error),
    CtSetup(ct_setup::Error<crate::intel_guc_mmio::Error<Fault>>),
    Ct(crate::intel_guc_ct::Error<Fault>),
    MediaControl { operation: &'static str, sequence: u32, descriptors: [u32; 6], error: crate::intel_guc_ct::Error<Fault> },
    SlpcReply(crate::intel_guc_transport::Reply),
    RcControlReply(crate::intel_guc_transport::Reply),
    SlpcState(u32),
    SlpcTasks(u32),
    SlpcCaps(u32),
    MediaBatch { result: u32 },
    MediaReceipt { observed: u32 },
    MediaStall { sequence:u32, batch:u64, tail:usize, saved_tail:u32, scheduled:bool,
        h2g_head:Result<u32,dma::Error>, h2g_tail:Result<u32,dma::Error>,
        progress:Result<[u32;6],gt::Error<Fault>>, cause:Box<Error> },
    MediaRegistration(crate::intel_guc_transport::Reply),

    Topology(crate::intel_topology::Error),
    Ppgtt(crate::intel_ppgtt::Error),
    Lrc(crate::intel_lrc::Error),
    Rcs(crate::intel_rcs::Failure),
    Owner{stage:u32,status:i32},
    Completion{expected:u32,low:u32,high:u32,batch:u32,context_tail:u32,ct_head:u32,ct_tail:u32,g2h:[u32;10],registers:[u32;8]},
    Irq(crate::intel_irq::Error<Fault>),
}
impl From<HostError> for Error {fn from(e:HostError)->Self{Self::Io(e)}}
#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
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
    fn window(&mut self,offset:u64)->Result<(&mut crate::pci_device::Bar<'a>,usize),HostError>{
        // The primary-plane flip registers share one page. A frame only
        // needs that page mapped while it owns BAR0.
        let bytes=if (0x70000..0x80000).contains(&offset) {4096} else {65536};
        let base=offset & !(bytes-1);
        if self.window.is_none() || self.base!=base {
            // A BAR has one affine borrow. Rotate bounded windows rather than
            // aliasing registers/table or exceeding the host mapping journal.
            self.window.take();
            self.window=Some(self.device.bar_window(0,base,bytes)?);
            self.base=base;
        }
        Ok((self.window.as_mut().ok_or(HostError::Denied)?,(offset-base) as usize))
    }
}
impl Bus for Registers<'_> {
    type Fault=Fault;
    fn read(&mut self,r:u32)->Result<u32,Fault>{let (bar,offset)=self.window(r as u64)?;Ok(bar.read32(offset)?)}
    fn write(&mut self,r:u32,v:u32)->Result<(),Fault>{let (bar,offset)=self.window(r as u64)?;Ok(bar.write32(offset,v)?)}
    fn publish(&mut self){crate::arch::dma::publish();}
    fn now_ns(&mut self)->u64{self.host.now_ns()}
    fn relax(&mut self){core::hint::spin_loop();}
}
// The network task requests a sample. Only the graphics owner accesses BAR0.
static POWER_REQUEST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[derive(Clone, Copy)]
pub(crate) struct PowerSample {
    pub time_ns: u64, pub actual_mhz: u32, pub requested_mhz: u32,
    pub limits: u32, pub rc6_ticks: u32, pub mc6_ticks: u32,
    pub dc_state_en: u32, pub pwr_well_ctl2: u32, pub dc5_count: u32, pub cdclk_ctl: u32,
    pub mbus_ctl: u32, pub plane_buf_cfg: u32,
    pub pmdemand_rsp: u32, pub pmdemand_ctl: u32,
    pub wm0: u32, pub wm5: u32, pub wm_sagv: u32, pub sagv_lat: u32,
    pub dp2_ctl: u32, pub psr2_status: u32, pub alpm_ctl: u32, pub pkg_c_lat: u32,
}
static POWER_SAMPLE: spin::Mutex<Option<PowerSample>> = spin::Mutex::new(None);

pub(crate) fn request_power_sample() -> Option<PowerSample> {
    POWER_REQUEST.store(true, core::sync::atomic::Ordering::Release);
    POWER_SAMPLE.try_lock().and_then(|slot| *slot)
}

pub(crate) fn power_sample_pending() -> bool {
    POWER_REQUEST.load(core::sync::atomic::Ordering::Acquire)
}

fn sample_if_requested(bus: &mut Registers<'_>) {
    if !POWER_REQUEST.swap(false, core::sync::atomic::Ordering::AcqRel) { return; }
    let mut read = || -> Result<PowerSample, Fault> {
        let actual = bus.read(0xc60)?;
        let rc6_ticks = bus.read(0x138108)?;
        let mc6_ticks = bus.read(0x138048).unwrap_or(0);
        let limits = bus.read(0x1381a8)? & 0xde3;
        let request = bus.read(0xa008)?;
        let dc_state_en = bus.read(0x45504).unwrap_or(0);
        let pwr_well_ctl2 = bus.read(0x45404).unwrap_or(0);
        let dc5_count = if (dc_state_en & 0x3) != 0 {
            bus.read(crate::intel_dmc::DMC_DC5_COUNT).unwrap_or(0)
        } else {
            0
        };
        let cdclk_ctl = bus.read(0x46000).unwrap_or(0);
        let mbus_ctl = bus.read(0x4438c).unwrap_or(0);
        let pmdemand_rsp = bus.read(0x45230).unwrap_or(0);
        let pmdemand_ctl = bus.read(0x45234).unwrap_or(0);
        let sagv_lat = bus.read(0x4578c).unwrap_or(0);
        let pkg_c_lat = bus.read(0x46460).unwrap_or(0);
        // Only read PW1/Pipe-A registers when PW1 is actually powered on so
        // 1 Hz telemetry never touches gated registers during DC5/DC6.
        let pw1_on = (pwr_well_ctl2 & 1) != 0;
        let (plane_buf_cfg, wm0, wm5, wm_sagv, dp2_ctl, psr2_status, alpm_ctl) = if pw1_on {
            (
                bus.read(0x7027c).unwrap_or(0),
                bus.read(0x70240).unwrap_or(0),
                bus.read(0x70254).unwrap_or(0),
                bus.read(0x70258).unwrap_or(0),
                bus.read(0x600a0).unwrap_or(0),
                bus.read(0x60940).unwrap_or(0),
                bus.read(0x60950).unwrap_or(0),
            )
        } else {
            (0, 0, 0, 0, 0, 0, 0)
        };
        Ok(PowerSample { time_ns: bus.now_ns(), actual_mhz: ((actual & 0x1ff) * 50 + 1) / 3,
            requested_mhz: ((request >> 23) * 50 + 1) / 3, limits, rc6_ticks, mc6_ticks,
            dc_state_en, pwr_well_ctl2, dc5_count, cdclk_ctl, mbus_ctl, plane_buf_cfg,
            pmdemand_rsp, pmdemand_ctl, wm0, wm5, wm_sagv, sagv_lat,
            dp2_ctl, psr2_status, alpm_ctl, pkg_c_lat })
    };
    let sample = read().ok();
    if let Some(mut slot) = POWER_SAMPLE.try_lock() {
        *slot = sample;
    } else {
        POWER_REQUEST.store(true, core::sync::atomic::Ordering::Release);
    }
}

struct MediaRegisters<'a,'b>(&'a mut Registers<'b>);
impl Bus for MediaRegisters<'_, '_> {
    type Fault = Fault;
    fn read(&mut self, r:u32)->Result<u32,Fault>{self.0.read(gt::Tile::Media.register(r))}
    fn write(&mut self, r:u32, value:u32)->Result<(),Fault>{self.0.write(gt::Tile::Media.register(r),value)}
    fn now_ns(&mut self)->u64{self.0.now_ns()}
    fn publish(&mut self){Bus::publish(self.0)}
    fn relax(&mut self){self.0.relax()}
}

impl ggtt::TableBus for Registers<'_> {
    type Fault=Fault;
    fn write_pte(&mut self,offset:u64,value:u64)->Result<(),Fault>{
        if offset<ggtt::TABLE_OFFSET{return Err(Fault::Io(HostError::Denied));}
        let host=self.host;
        let (table,relative)=self.window(offset)?;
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
        let direct_domain = || {
            let platform=crate::board::dma::Platform::from_intel_contract(interpreter,proof).map_err(Error::Platform)?;
            dma::Domain::admit(device,platform).map_err(Error::Domain)
        };
        let admitted = if interpreter.dma_tables().map_err(|_|Error::Domain(dma::Error::Firmware))?.dmar.is_some() {
            dma::Domain::admit_intel_graphics(host,device,interpreter,proof).map_err(Error::Domain)?
        } else { direct_domain()? };
        let domain=Box::leak(Box::new(admitted));
        let allocate_cpu=|count:u64|->Result<dma::CpuBuffer<'static,'static,'static,'static>,Error>{
            let pages=frames.allocate(count,1).map_err(|_|HostError::NoMemory)?;
            domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)
        };
        let allocate_media_control=|count:u64|->Result<dma::CpuBuffer<'static,'static,'static,'static>,Error>{
            let pages=frames.allocate_wc(count).map_err(|_|HostError::NoMemory)?;
            domain.map_owned(pages,dma::Direction::Bidirectional,(1<<40)-1).map_err(Error::Mapping)
        };
        let allocate=|bytes:&[u8]|->Result<dma::DeviceBuffer<'static,'static,'static,'static>,Error>{
            let count=bytes.len().max(1).div_ceil(4096) as u64;
            let mut cpu=allocate_cpu(count)?;
            cpu.as_bytes_mut().fill(0);
            cpu.as_bytes_mut()[..bytes.len()].copy_from_slice(bytes);
            cpu.publish_nonsnooping().map_err(Error::Mapping)
        };
        let pci_id = (device.config_read(0, Width::U32)? >> 16) as u16;
        let pci_revision = device.config_read(8, Width::U32)? as u8;
        let bytes = crate::intel_guc_firmware::pinned_for_device(pci_id);
        let image=crate::intel_guc_firmware::inspect(bytes).map_err(Error::Firmware)?;
        let scratch=allocate(&[])?;
        let allocate_surface = |horizontal| {
            let mut surface = allocate_cpu(display_timing::SCANOUT_BYTES.div_ceil(4096) as u64)?;
            display_timing::initialize_scanout(surface.as_bytes_mut(), horizontal);
            surface.publish_nonsnooping().map_err(Error::Mapping)
        };
        let scanout = [allocate_surface(false)?, allocate_surface(true)?];
        let cursor = {
            let mut cur = allocate_cpu(display_timing::CURSOR_BYTES.div_ceil(4096) as u64)?;
            display_timing::initialize_cursor(cur.as_bytes_mut());
            cur.publish_nonsnooping().map_err(Error::Mapping)?
        };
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
        let media_doorbells = {
            let mut bus = Registers { device, window: None, base: 0, pending_reads: 0, host };
            gt::with_forcewake(&mut MediaRegisters(&mut bus), |bus| {
                Ok(((bus.read(0xd08).map_err(gt::Error::Io)? >> 16) & 255) + 1)
            }).map_err(Error::Wake)?
        };
        let mut cpu = allocate_cpu((size / 4096) as u64)?;
        boot::initialize_ads(cpu.as_bytes_mut(), MEDIA_ADS, image.private_bytes, media_doorbells).map_err(Error::Boot)?;
        boot::admit_vcs0(cpu.as_bytes_mut(), MEDIA_ADS, image.private_bytes, MEDIA_LOG, MEDIA_GOLDEN).map_err(Error::Boot)?;
        let media_ads = cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu = allocate_cpu((boot::LOG_BYTES / 4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let media_log = cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu = allocate_cpu((boot::VCS_GOLDEN_BYTES / 4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let media_golden = cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let media_parameters = boot::parameters(MEDIA_ADS, size, MEDIA_LOG, pci_id, pci_revision).map_err(Error::Boot)?;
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
        let mut cpu = allocate_media_control((ct_setup::BYTES / 4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let media_ct = cpu.publish();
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
        let media_batch = crate::intel_lrc::store_batch(0x100000 + VCS_RESULT_OFFSET as u64, VCS_RESULT)
            .map_err(Error::Lrc)?;
        for (slot, word) in cpu.as_bytes_mut()[VCS_BATCH_OFFSET..].chunks_exact_mut(4).zip(media_batch) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        let batch=cpu.publish();
        // Space for ANV's 8-GiB zero heap plus disjoint BO page tables.
        let ppgtt_staging=allocate_cpu(8192)?;
        let mut cpu=allocate_cpu(8192)?;
        let root=cpu.address().get();
        let ledger=Arc::new(Ledger::open(geometry.address_bytes(),||{
            // The PCI claim performed FLR. Before draining a previous epoch,
            // recheck bus mastering and every available primary plane.
            let fenced=matches!(device.config_read(4,Width::U16),Ok(command) if command&4==0);
            let mut bus=Registers{device,window:None,base:0,pending_reads:0,host};
            let blank=bus.read(0x51000).is_ok_and(|dfsm|dfsm!=u32::MAX &&
                display_timing::Pipe::available(dfsm).all(|pipe|
                    matches!(bus.read(0x70180+pipe.offset()),Ok(v) if v&(1<<31)==0)));
            (fenced,blank)
        })?);
        let boot_va=Some(ledger.claim(1,1,0x100000,3*ggtt::PAGE).ok_or(HostError::NoMemory)?);
        crate::intel_ppgtt::build(cpu.as_bytes_mut(),root,&[
            crate::intel_ppgtt::Mapping{gpu:0x100000,dma:completion.address().get(),bytes:4096,writable:true,pat:3},
            crate::intel_ppgtt::Mapping{gpu:0x101000,dma:batch.address().get(),bytes:4096,writable:false,pat:3},
            // Xe2/Xe3 command streamer prefetches up to 4 KiB ahead of BB_START.
            crate::intel_ppgtt::Mapping{gpu:0x102000,dma:scratch.address().get(),bytes:4096,writable:false,pat:2},
        ]).map_err(Error::Ppgtt)?;
        // Page-table walkers are distinct from CTB's snooping traffic. Clean
        // the CPU-owned tree before retention; no live PPGTT edits occur here.
        let ppgtt=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        // Xe3 (Panther Lake, vm_max_level=4, va_bits=48) always walks 5 page-table levels:
        // PML5[0] points to the 4-level PML4 at `ppgtt.address()`.
        let mut pml5_cpu = allocate_cpu(1)?;
        pml5_cpu.as_bytes_mut().fill(0);
        pml5_cpu.as_bytes_mut()[..8].copy_from_slice(&(root | 3).to_le_bytes());
        let pml5 = pml5_cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let is_ptl = crate::intel_gpu::is_panther_lake(pci_id);
        let hw_root = if is_ptl { pml5.address().get() } else { root };
        let mut cpu=allocate_cpu((crate::intel_lrc::RING_BYTES/4096) as u64)?;
        cpu.as_bytes_mut().fill(0);
        let ring=cpu.publish();
        let mut cpu=allocate_cpu(1)?;
        cpu.as_bytes_mut().fill(0);
        let hwsp=cpu.publish();
        let mut cpu=allocate_cpu((crate::intel_lrc::BYTES/4096) as u64)?;
        let lrca=crate::intel_lrc::initialize(cpu.as_bytes_mut(),crate::intel_lrc::GGTT,
            crate::intel_lrc::RING_GGTT,crate::intel_lrc::RING_BYTES,hw_root,
            (gmd>>22) as u16,((gmd>>14)&255) as u8).map_err(Error::Lrc)?;
        let context=cpu.publish_nonsnooping().map_err(Error::Mapping)?;
        let mut cpu = allocate_media_control(1)?;
        cpu.as_bytes_mut().fill(0);
        let vcs_ring = cpu.publish();
        let mut cpu = allocate_media_control(1)?;
        cpu.as_bytes_mut().fill(0);
        let vcs_hwsp = cpu.publish();
        let vcs_fence = allocate_media_control(1)?.publish();
        let mut cpu = allocate_media_control((crate::intel_lrc::VCS_BYTES / 4096) as u64)?;
        let vcs_lrca = crate::intel_lrc::initialize_vcs0_for(cpu.as_bytes_mut(), VCS_CONTEXT, VCS_RING, hw_root, is_ptl)
            .map_err(Error::Lrc)?;
        let vcs_context = cpu.publish();
        let mut cpu = allocate_cpu(2)?;
        boot::initialize_slpc(cpu.as_bytes_mut()).map_err(Error::Boot)?;
        let slpc = cpu.publish();
        let mut parameters=boot::parameters(boot::ADS_BASE,size,boot::LOG_BASE,
            pci_id, pci_revision).map_err(Error::Boot)?;
        parameters[2] |= 1 << 2; // Graphics GuC owns GT frequency selection.
        Ok(Memory{ledger,boot_va,pci_id,slpc_range_mhz:(0,0),slpc,domain,scanout:Some(scanout),cursor,scratch,firmware,signature,ads,log,parameters,media_ads,media_golden,vcs_ring,vcs_fence,vcs_hwsp,vcs_context,vcs_lrca,vcs_tail:0,vcs_sequence:0,vcs_scheduled:false,media_queue:None,media_ct,media_log,media_parameters,hwconfig,hwconfig_copy:None,topology:None,timestamp_frequency:0,
            frames,ppgtt_staging,ppgtt,pml5,completion,alternate,fence,context,ring,batch,lrca,golden,hwsp,ppgtt_updates:crate::intel_ppgtt::Updates::default(),rcs_queue:crate::intel_rcs::Queue::default(),rcs_attempted:false,rcs_registered:false,scheduled:false,render_lost:false,retirement_attempted:false,owner_disabled:None,ct,ct_started:false,ct_queue:None,ggtt_pending_reads:0,geometry})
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
        gt::setup_pat_for(bus, memory.pci_id)?;
        gt::setup_mocs_for(bus, memory.pci_id)?;
        memory.scratch.before_doorbell();
        memory.cursor.before_doorbell();
        // GGTT aperture accesses reach stolen system memory through the GPU.
        // Match i915's pci_set_master-before-GGTT-population ordering, through
        // our authenticated domain rather than raw PCI configuration writes.
        memory.domain.enable_bus_master().map_err(|e|gt::Error::Io(Fault::BusMaster(e)))?;
        let scanout=memory.scanout.as_ref().expect("boot scanout");
        let mappings=[
            ggtt::Mapping{gpu:u64::from(display_timing::SCANOUT_GGTT),dma:scanout[0].address().get(),bytes:scanout[0].len() as u64,pat:2},
            ggtt::Mapping{gpu:u64::from(display_timing::SECOND_SCANOUT_GGTT),dma:scanout[1].address().get(),bytes:scanout[1].len() as u64,pat:2},
            ggtt::Mapping{gpu:u64::from(display_timing::CURSOR_GGTT),dma:memory.cursor.address().get(),bytes:memory.cursor.len() as u64,pat:2},
            ggtt::Mapping{gpu:u64::from(FENCE_GGTT),dma:memory.fence.address().get(),bytes:4096,pat:3},
            ggtt::Mapping{gpu:0x07300000,dma:memory.hwsp.address().get(),bytes:4096,pat:3},
            ggtt::Mapping{gpu:0x0200_0000,dma:memory.firmware.address().get(),bytes:memory.firmware.len() as u64,pat:2},
            ggtt::Mapping{gpu:0x0210_0000,dma:memory.signature.address().get(),bytes:memory.signature.len() as u64,pat:2},
            ggtt::Mapping{gpu:u64::from(SLPC_GGTT),dma:memory.slpc.address().get(),bytes:8192,pat:3},
            ggtt::Mapping{gpu:boot::ADS_BASE,dma:memory.ads.address().get(),bytes:memory.ads.len() as u64,pat:2},
            ggtt::Mapping{gpu:MEDIA_ADS,dma:memory.media_ads.address().get(),bytes:memory.media_ads.len() as u64,pat:2},
            ggtt::Mapping{gpu:MEDIA_GOLDEN,dma:memory.media_golden.address().get(),bytes:memory.media_golden.len() as u64,pat:2},
            ggtt::Mapping{gpu:VCS_FENCE,dma:memory.vcs_fence.address().get(),bytes:4096,pat:2},
            ggtt::Mapping{gpu:VCS_HWSP,dma:memory.vcs_hwsp.address().get(),bytes:4096,pat:2},
            ggtt::Mapping{gpu:VCS_CONTEXT,dma:memory.vcs_context.address().get(),bytes:memory.vcs_context.len() as u64,pat:2},
            ggtt::Mapping{gpu:VCS_RING,dma:memory.vcs_ring.address().get(),bytes:memory.vcs_ring.len() as u64,pat:2},
            ggtt::Mapping{gpu:MEDIA_CT,dma:memory.media_ct.address().get(),bytes:memory.media_ct.len() as u64,pat:2},
            ggtt::Mapping{gpu:MEDIA_LOG,dma:memory.media_log.address().get(),bytes:memory.media_log.len() as u64,pat:2},
            ggtt::Mapping{gpu:boot::LOG_BASE,dma:memory.log.address().get(),bytes:memory.log.len() as u64,pat:2},
            ggtt::Mapping{gpu:crate::intel_hwconfig::GGTT,dma:memory.hwconfig.address().get(),bytes:memory.hwconfig.len() as u64,pat:2},
            ggtt::Mapping{gpu:ct_setup::GGTT,dma:memory.ct.address().get(),bytes:memory.ct.len() as u64,pat:3},
            ggtt::Mapping{gpu:crate::intel_lrc::GGTT,dma:memory.context.address().get(),bytes:memory.context.len() as u64,pat:3},
            ggtt::Mapping{gpu:crate::intel_lrc::RING_GGTT,dma:memory.ring.address().get(),bytes:memory.ring.len() as u64,pat:3},
            ggtt::Mapping{gpu:boot::GOLDEN_RCS,dma:memory.golden.address().get(),bytes:memory.golden.len() as u64,pat:2},
        ];
        for mapping in &mappings {
            // Owner zero reserves permanent boot translations until FLR.
            memory.ledger.claim(0,0,mapping.gpu,mapping.bytes)
                .ok_or(gt::Error::Io(Fault::Layout(ggtt::Error::Overlap)))?;
        }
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
        // These locked fields survive FLR on each qualified device. Do not
        // overwrite a lock or guess a different WOPCM/host-firmware layout.
        let expected_offset = if crate::intel_gpu::is_panther_lake(memory.pci_id) {
            0x600003
        } else {
            0x200003
        };
        if size != 0xd0001 || offset != expected_offset {
            return Err(gt::Error::Io(Fault::Wopcm{size,offset}));
        }
        memory.firmware.before_doorbell();
        memory.signature.before_doorbell();
        memory.ads.before_doorbell();
        memory.log.before_doorbell();
        uploaded=Some(crate::intel_guc_upload::transfer(bus,crate::intel_guc_firmware::pinned_for_device(memory.pci_id),
            crate::intel_guc_upload::Location{code:0x0200_0000,signature:0x0210_0000,wopcm_bytes:0xd0000}));
        Ok(())
    }).map_err(Error::Wake)?;
    uploaded.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Upload)
}

/// GT1 shares the GGTT and immutable firmware with GT0. Its ADS, firmware
/// private area, scratch parameters and log remain exclusively owned by GT1.
pub fn boot_media(memory:&mut Memory, device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost, qualify_resume:bool)->Result<u32,Error>{
    if !memory.domain.belongs_to(device) || device.config_read(4,Width::U16)? & 7 != 6 {
        return Err(Error::Io(HostError::Denied));
    }
    let mut registers = Registers{device,window:None,base:0,pending_reads:0,host};
    let pci_id = memory.pci_id;
    let status = gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| {
        gt::program_pat_for(bus, pci_id)?;
        let size = bus.read(0xc050).map_err(gt::Error::Io)?;
        let offset = bus.read(0xc340).map_err(gt::Error::Io)?;
        let expected_offset = if crate::intel_gpu::is_panther_lake(pci_id) {
            0x504003
        } else {
            0x104003
        };
        if size != 0xd0001 || offset != expected_offset {
            return Err(gt::Error::Io(Fault::Wopcm{size,offset}));
        }
        let status = bus.read(0xc000).map_err(gt::Error::Io)?;
        let dma = bus.read(0xc314).map_err(gt::Error::Io)?;
        if status & 1 == 0 || dma & 1 != 0 {
            return Err(gt::Error::Io(Fault::BootState{status,dma}));
        }
        bus.write(0xcee8,1).map_err(gt::Error::Io)?;
        bus.write(0xc180,0).map_err(gt::Error::Io)?;
        for (i, value) in memory.media_parameters.iter().enumerate() {
            bus.write(0xc184 + 4*i as u32,*value).map_err(gt::Error::Io)?;
        }
        memory.media_ads.before_doorbell();
        memory.media_log.before_doorbell();
        Ok(crate::intel_guc_upload::transfer(bus, crate::intel_guc_firmware::pinned_for_device(pci_id),
            crate::intel_guc_upload::Location{code:0x0200_0000,signature:0x0210_0000,wopcm_bytes:0xd0000}))
    }).map_err(Error::Wake)?.map_err(Error::Upload)?;
    memory.media_ct.before_doorbell();
    gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| {
        Ok(ct_setup::enable(MEDIA_CT, memory.media_ct.len(),
            |words| crate::intel_guc_mmio::media_request(bus, words)))
    }).map_err(Error::Wake)?.map_err(Error::CtSetup)?;
    memory.vcs_hwsp.before_doorbell();
    let pci_id = memory.pci_id;
    gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| gt::start_vcs0_for(bus, VCS_HWSP, pci_id))
        .map_err(Error::Wake)?;
    drop(registers);
    memory.media_queue = Some(crate::intel_guc_ct::Queue::open(1));
    // One dispatch supplies the saved context used by later video clients.
    // Only the explicit diagnostic exercises resubmission here.
    for _ in 0..if qualify_resume { 2 } else { 1 } {
        let fence=memory.ledger.submit(VCS,[]).ok_or(HostError::NoMemory)?;
        execute_vcs(memory, device, host, 0x101000 + VCS_BATCH_OFFSET as u64)
            .inspect_err(|_|memory.ledger.poison())?;
        memory.ledger.advance(VCS,fence)?;
        // SAFETY: the retired batch wrote this aligned word in the coherent completion page.
        let result = unsafe { memory.completion.read_u32(VCS_RESULT_OFFSET) }.map_err(Error::Mapping)?;
        if result != VCS_RESULT { return Err(Error::MediaBatch { result }); }
    }
    // The ADS reserves a golden context before the first dispatch. Once the
    // initial VCS workload has switched out, publish its actual saved state.
    let mut registers = Registers { device, window: None, base: 0, pending_reads: 0, host };
    let mut send = alloc::vec![0; ct_setup::H2G_BYTES / 4];
    let mut recv = alloc::vec![0; ct_setup::G2H_BYTES / 4];
    let mut out = [0; crate::intel_guc_transport::MAX_MESSAGE_WORDS];
    disable_vcs(memory, &mut registers, &mut send, &mut recv, &mut out)?;
    let mut state = alloc::vec![0; crate::intel_lrc::VCS_BYTES];
    // SAFETY: disable completion returns context ownership. The media GuC
    // has no other registered contexts or pending submissions.
    unsafe {
        memory.vcs_context.read_owned_payload(0, &mut state).map_err(Error::Mapping)?;
        memory.media_golden.write_owned_nonsnooping(0, &state).map_err(Error::Mapping)?;
    }
    // Enable Media GuC firmware RC6/MC6 control (SETUP_PC_GUCRC mode=1) so GT1
    // enters MC6 when idle instead of keeping the SoC out of Package C-states.
    if let Some(queue) = memory.media_queue.as_mut() {
        let mut rc = None;
        gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| {
            let mut io = CtIo {
                memory: &mut memory.media_ct,
                registers: bus.0,
                notify: crate::intel_guc_mmio::MEDIA_NOTIFY,
            };
            rc = Some(queue.request(&mut io, 0x3004, &[1], &mut send, &mut recv, &mut out));
            Ok(())
        })
        .map_err(Error::Wake)?;
        let rc = rc.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)?;
        if rc.kind != crate::intel_guc_transport::ReplyKind::Success || rc.words != 2 || rc.data != 0 {
            return Err(Error::RcControlReply(rc));
        }
    }
    Ok(status)
}

// The caller owns the batch mapping through retirement. A failed submission
// consumes the queue until reset, retaining all uncertain device backing.
fn execute_vcs(memory: &mut Memory, device: &'static crate::pci_device::Device<'static>,
    host: &'static crate::acpi_host::BootstrapHost, batch: u64) -> Result<(), Error> {
    if !memory.domain.belongs_to(device) { return Err(Error::Io(HostError::Denied)); }
    let sequence = memory.vcs_sequence.checked_add(1).ok_or(Error::Io(HostError::Denied))?;
    let commands = crate::intel_lrc::vcs_batch_commands(batch,
        VCS_FENCE, sequence).map_err(Error::Lrc)?;
    let mut queue = memory.media_queue.take().ok_or(Error::Io(HostError::Denied))?;
    for (index, value) in commands.iter().enumerate() {
        // SAFETY: the preceding fence completed; these ring slots are outside the preceding packet.
        let offset = (memory.vcs_tail + index * 4) % memory.vcs_ring.len();
        unsafe { memory.vcs_ring.write_u32(offset,*value) }.map_err(Error::Mapping)?;
    }
    memory.vcs_ring.before_doorbell();
    let tail = (memory.vcs_tail + commands.len() * 4) % memory.vcs_ring.len();
    let mut registers = Registers { device, window: None, base: 0, pending_reads: 0, host };
    let mut send = alloc::vec![0; ct_setup::H2G_BYTES / 4];
    let mut recv = alloc::vec![0; ct_setup::G2H_BYTES / 4];
    let mut out = [0; crate::intel_guc_transport::MAX_MESSAGE_WORDS];
    // Page-table replacement disables VCS before publishing any PTE. A
    // continuously scheduled context therefore still uses the same mappings.
    if !memory.vcs_scheduled {
        let exchange = gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| {
            let mut io = CtIo { memory: &mut memory.media_ct, registers: bus.0, notify: crate::intel_guc_mmio::MEDIA_NOTIFY };
            Ok(queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::Engines,&mut io, &mut send, &mut recv, &mut out))
        }).map_err(Error::Wake)?;
        exchange.map_err(|error| media_control_error(&memory.media_ct, "invalidate", sequence, error))?;
    }
    let registration = crate::intel_lrc::vcs_registration(1, memory.vcs_lrca).map_err(Error::Lrc)?;
    let submitted = gt::with_forcewake(&mut MediaRegisters(&mut registers), |bus| gt::with_vcs_wake(bus, |bus| {
        let mut io = CtIo { memory: &mut memory.media_ct, registers: bus.0, notify: crate::intel_guc_mmio::MEDIA_NOTIFY };
        Ok((|| {
            if memory.vcs_sequence == 0 {
                let reply = queue.request(&mut io, 0x4502, &registration, &mut send, &mut recv, &mut out)
                    .map_err(|error| media_control_error(io.memory, "register", sequence, error))?;
                if reply.kind != crate::intel_guc_transport::ReplyKind::Success || reply.data != 0 || reply.words != 2 {
                    return Err(Error::MediaRegistration(reply));
                }
            }
            // SAFETY: the CPU publishes the GuC context tail after writing the ring.
            unsafe { memory.vcs_context.write_u32(4096 + 7 * 4,tail as u32) }.map_err(Error::Mapping)?;
            memory.vcs_context.before_doorbell();
            if !memory.vcs_scheduled {
                queue.schedule(&mut io, 1, &mut send, &mut recv, &mut out)
                    .map_err(|error| media_control_error(io.memory, "enable", sequence, error))?;
            } else {
                queue.submit(&mut io, 1, &mut send)
                    .map_err(|error| media_control_error(io.memory, "submit", sequence, error))?;
            }
            let start = host.now_ns();
            loop {
                // SAFETY: VCS0 exclusively writes this aligned word on the retained WC fence page.
                let observed = unsafe { memory.vcs_fence.read_u32(0) }.map_err(Error::Mapping)?;
                if observed == sequence { break Ok(()); }
                if host.now_ns().saturating_sub(start) >= 1_000_000_000 {
                    break Err(Error::MediaReceipt { observed });
                }
                core::hint::spin_loop();
            }
        })())
    })).map_err(Error::Wake)?;
    if let Err(error) = submitted {
        let progress = gt::with_forcewake(&mut MediaRegisters(&mut registers), gt::vcs_progress);
        // SAFETY: the aligned context and CT fields remain mapped through failure.
        let saved_tail = unsafe { memory.vcs_context.read_u32(4096 + 7 * 4) }.map_err(Error::Mapping)?;
        let h2g_head = unsafe { memory.media_ct.read_u32(ct_setup::H2G_DESCRIPTOR) };
        let h2g_tail = unsafe { memory.media_ct.read_u32(ct_setup::H2G_DESCRIPTOR + 4) };
        return Err(Error::MediaStall { sequence, batch, tail, saved_tail, scheduled: memory.vcs_scheduled,
            h2g_head, h2g_tail, progress, cause: Box::new(error) });
    }
    memory.vcs_tail = tail;
    memory.vcs_sequence = sequence;
    memory.vcs_scheduled = true;
    memory.media_queue = Some(queue);
    Ok(())
}

fn disable_vcs(memory: &mut Memory, registers: &mut Registers, send: &mut [u32], recv: &mut [u32],
    out: &mut [u32]) -> Result<(), Error> {
    if !memory.vcs_scheduled { return Ok(()); }
    let queue = memory.media_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
    gt::with_forcewake(&mut MediaRegisters(registers), |bus| {
        let mut io = CtIo { memory: &mut memory.media_ct, registers: bus.0, notify: crate::intel_guc_mmio::MEDIA_NOTIFY };
        Ok(queue.disable(&mut io, 1, send, recv, out))
    }).map_err(Error::Wake)?.map_err(|error| media_control_error(&memory.media_ct,
        "disable", memory.vcs_sequence, error))?;
    memory.vcs_scheduled = false;
    Ok(())
}

fn media_control_error(ct: &dma::DeviceBuffer<'_, '_, '_, '_>, operation: &'static str,
    sequence: u32, error: crate::intel_guc_ct::Error<Fault>) -> Error {
    let mut descriptors = [0; 6];
    for (index, value) in descriptors.iter_mut().enumerate() {
        let base = if index < 3 { ct_setup::H2G_DESCRIPTOR } else { ct_setup::G2H_DESCRIPTOR };
        // SAFETY: both coherent descriptors stay mapped until device reset.
        *value = match unsafe { ct.read_u32(base + index % 3 * 4) } {
            Ok(word) => word,
            Err(fault) => return Error::Mapping(fault),
        };
    }
    Error::MediaControl { operation, sequence, descriptors, error }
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
    memory.topology=Some(crate::intel_topology::inspect(memory.pci_id,raw,summary).map_err(Error::Topology)?);
    memory.timestamp_frequency=gt::with_forcewake(&mut bus,gt::timestamp_frequency).map_err(Error::Wake)?;
    Ok(summary)
}

/// One-shot registration. Even a partial registration consumes this attempt;
/// uncertain device ownership requires reset, never in-place reinitialization.
pub fn enable_ct(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<(u32,u32,u32),Error>{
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
    let caps = gt::with_forcewake(&mut bus, |bus| {
        // Allow the GuC to receive ARAT timer expiry events for SLPC.
        let mask = bus.read(0xa168).map_err(gt::Error::Io)?;
        bus.write(0xa168, mask & !(1 << 9)).map_err(gt::Error::Io)?;
        bus.read(0x138000).map_err(gt::Error::Io)
    }).map_err(Error::Wake)?;
    drop(bus); // Release the BAR window before request_ct acquires it.
    memory.ct_queue=Some(crate::intel_guc_ct::Queue::registered());
    let send_event = |memory: &mut Memory, event: u32, arg0: u32, arg1: u32| -> Result<(), Error> {
        let reply = request_ct(memory, device, host, 0x3003, &[(event << 8) | 2, arg0, arg1])?;
        if reply.kind != crate::intel_guc_transport::ReplyKind::Success || reply.data != 0 || reply.words != 2 {
            return Err(Error::SlpcReply(reply));
        }
        Ok(())
    };
    memory.slpc.before_doorbell();
    send_event(memory, 0, SLPC_GGTT, 0)?; // RESET
    let start = host.now_ns();
    loop {
        // SAFETY: GuC publishes the aligned global_state field in coherent memory.
        let state = unsafe { memory.slpc.read_u32(4) }.map_err(Error::Mapping)?;
        if state == 3 { break; }
        if host.now_ns().wrapping_sub(start) >= 100_000_000 { return Err(Error::SlpcState(state)); }
        core::hint::spin_loop();
    }
    let rp0 = caps & 0x1ff;
    let rpn = (caps >> 16) & 0x1ff;
    if rpn == 0 || rp0 < rpn { return Err(Error::SlpcCaps(caps)); }
    // MTL fused ratios use 50/3 MHz units. GuC expects whole MHz.
    send_event(memory, 6, 7, (rp0 * 50 + 1) / 3)?;
    send_event(memory, 5, SLPC_GGTT, 0)?; // QUERY_TASK_STATE
    // SAFETY: the completed query published the aligned task status word.
    let tasks = unsafe { memory.slpc.read_u32(128) }.map_err(Error::Mapping)?;
    if tasks & 1 == 0 { return Err(Error::SlpcTasks(tasks)); }
    // SAFETY: the completed query published the adjacent frequency limits.
    let limits = unsafe { memory.slpc.read_u32(132) }.map_err(Error::Mapping)?;
    memory.slpc_range_mhz=((((limits>>8)&0xff)*50+1)/3,(rp0*50+1)/3);
    // Complete SLPC startup with the Xe base power profile and the GuC
    // compute strategy. Firmware continues to choose the operating point
    // within the fused limits for graphics and compute workloads.
    send_event(memory, 6, 26, 1)?; // PARAM_STRATEGIES: OPTIMIZED_STRATEGY_COMPUTE
    send_event(memory, 6, 27, 0)?; // PARAM_POWER_PROFILE: BASE
    // The render GuC owns RC6 entry and exit independently of SLPC.
    // SETUP_PC_GUCRC takes one mode word (1 = firmware control).
    let rc = request_ct(memory, device, host, 0x3004, &[1])?;
    if rc.kind != crate::intel_guc_transport::ReplyKind::Success || rc.words != 2 || rc.data != 0 {
        return Err(Error::RcControlReply(rc));
    }
    Ok((rpn, rp0, limits))
}

struct CtIo<'a,'r>{notify:u32,memory:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,registers:&'a mut Registers<'r>}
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
    fn notify(&mut self)->Result<(),Fault>{self.memory.before_doorbell();self.registers.write(self.notify,1)}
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
    held_wake:Option<&'a gt::RenderWake>,
}
fn publish_ppgtt_at(
    dst: &mut dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    offset: usize,
    tables: &[u8],
) -> Result<(), Error> {
    if offset.checked_add(tables.len()).is_none_or(|end| end > dst.len()) {
        return Err(Error::Io(HostError::Denied));
    }
    // SAFETY: callers either disabled context scheduling or publish newly
    // populated non-overlapping PPGTT entries strictly bottom-up (L1..L4)
    // with CLFLUSHOPT+MFENCE per level; Intel PPGTT pages are GPU read-only.
    unsafe { dst.write_owned_table_pages(offset, tables) }.map_err(Error::Mapping)
}

fn publish_ppgtt_pages(
    dst: &mut dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    staging: &[u8],
    pages: &[usize],
) -> Result<(), Error> {
    let mut i = 0;
    while i < pages.len() {
        let start = pages[i];
        let mut end = start + 1;
        i += 1;
        while i < pages.len() && pages[i] == end {
            end += 1;
            i += 1;
        }
        let byte_start = start * crate::intel_ppgtt::PAGE;
        let byte_end = end * crate::intel_ppgtt::PAGE;
        if byte_end > staging.len() {
            return Err(Error::Io(HostError::Denied));
        }
        publish_ppgtt_at(dst, byte_start, &staging[byte_start..byte_end])?;
    }
    Ok(())
}

/// Publish dirty PPGTT pages strictly bottom-up by level (L1 PT -> L2 PD ->
/// L3 PDP -> L4 PML4), completing `CLFLUSHOPT + MFENCE` on every child level
/// before writing any parent level that references it.
fn publish_ppgtt_pages_leveled(
    dst: &mut dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    staging: &[u8],
    pages: &[usize],
    level_ends: [usize; 4],
) -> Result<(), Error> {
    let mut start = 0;
    for end in level_ends {
        if end < start || end > pages.len() {
            return Err(Error::Io(HostError::Denied));
        }
        if end > start {
            publish_ppgtt_pages(dst, staging, &pages[start..end])?;
        }
        start = end;
    }
    if start != pages.len() {
        publish_ppgtt_pages(dst, staging, &pages[start..])?;
    }
    Ok(())
}

impl PpgttIo<'_,'_>{
    fn publish_at(&mut self, offset: usize, tables: &[u8]) -> Result<(), Error> {
        publish_ppgtt_at(self.tables, offset, tables)
    }
    fn publish_pages(&mut self, staging: &[u8], pages: &[usize]) -> Result<(), Error> {
        publish_ppgtt_pages(self.tables, staging, pages)
    }
}
impl crate::intel_ppgtt::UpdateIo for PpgttIo<'_,'_>{
    type Error=Error;
    type Disabled=Option<crate::intel_guc_transport::Reply>;
    type Invalidated=(u32,crate::intel_guc_transport::Reply);
    fn disable(&mut self)->Result<Self::Disabled,Error>{
        if self.already_disabled{return Ok(None);}
        let mut result=None;
        gt::RenderWake::with(self.held_wake,self.registers,|registers|{
            let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:self.ct,registers};
            result=Some(self.queue.disable(&mut io,1,self.send,self.recv,self.out));
            Ok(())
        }).map_err(Error::Wake)?;
        result.ok_or(Error::Io(HostError::Denied))?.map(Some).map_err(Error::Ct)
    }
    fn publish(&mut self,tables:&[u8])->Result<(),Error>{
        self.publish_at(0, tables)
    }
    fn invalidate(&mut self)->Result<Self::Invalidated,Error>{
        let mut result=None;
        gt::RenderWake::with(self.held_wake,self.registers,|registers|{
            let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:self.ct,registers};
            result=Some(self.queue.invalidate_tlb(crate::intel_guc_ct::TlbTarget::Engines,&mut io,self.send,self.recv,self.out));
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
        let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut memory.ct,registers:bus};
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
    pci_id: u16,
    ring:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    context:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    fence:&'a dma::DeviceBuffer<'static,'static,'static,'static>,
    hwsp:&'a dma::DeviceBuffer<'static,'static,'static,'static>,
    ct:&'a mut dma::DeviceBuffer<'static,'static,'static,'static>,
    queue:&'a mut crate::intel_guc_ct::Queue,
    registers:&'a mut Registers<'r>,route:&'a crate::pci_device::MsiRoute,
    send:&'a mut [u32],recv:&'a mut [u32],out:&'a mut [u32],
    irq_event:Option<&'a crate::completion_event::Event>,
    interrupts:&'a mut crate::intel_irq::Interrupts,
    first:bool,resume:bool,
    held_wake:Option<&'a gt::RenderWake>,
    records:Option<&'a [owner::Record]>,
}
impl crate::intel_rcs::Io for RcsIo<'_,'_>{
    type Error=Error;
    type Scheduled=Option<crate::intel_guc_transport::Reply>;
    fn publish(&mut self,packet:&crate::intel_rcs::Packet)->Result<(),Error>{
        // The queue reserved this entire packet before publishing the tail.
        // Neither the GuC nor the engine can read the new words yet.
        unsafe {
            if !packet.padding.is_empty() {
                self.ring.fill_owned_payload(packet.padding.start,packet.padding.len(),0)
                    .map_err(Error::Mapping)?;
            }
            let bytes=core::slice::from_raw_parts(packet.words.as_ptr().cast::<u8>(),
                core::mem::size_of_val(&packet.words));
            self.ring.write_owned_payload(packet.start,bytes).map_err(Error::Mapping)?;
        }
        // SAFETY: CPU-owned GuC tail field, written after ring publication.
        unsafe{self.context.write_u32(4096+7*4,packet.tail)}.map_err(Error::Mapping)?;
        self.context.before_doorbell();
        Ok(())
    }
    fn kick(&mut self)->Result<Self::Scheduled,Error>{
        let mut result=None;
        gt::RenderWake::with(self.held_wake,self.registers,|registers|{
            if self.first{self.hwsp.before_doorbell();gt::start_rcs(registers,0x07300000)?;gt::apply_rcs_workarounds_for(registers, self.pci_id)?;}
            let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:self.ct,registers};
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
    fn fence_slot(&mut self,offset:usize)->Result<u64,Error>{
        // SAFETY: aligned coherent PAT[3] status page, written only by GPU.
        unsafe{self.fence.read_u64(offset)}.map_err(Error::Mapping)
    }
    fn irq_count(&mut self)->Result<u64,Error>{
        self.interrupts.service(self.registers,self.route.binding.count(),self.interrupts.owned_pipes()).map_err(Error::Irq)
    }
    fn acknowledge(&mut self)->Result<u32,Error>{
        self.interrupts.take_render().ok_or(Error::Irq(crate::intel_irq::Error::Count))
    }
    fn try_acknowledge(&mut self)->Result<Option<u32>,Error>{
        Ok(self.interrupts.take_render())
    }
    fn now_ns(&mut self)->u64{self.registers.now_ns()}
    fn relax(&mut self){core::hint::spin_loop();}
    fn wait_irq(&mut self,_baseline:u64,deadline:u64){
        if let Some(event)=self.irq_event {
            let observed=event.snapshot();
            if self.route.binding.count()==self.interrupts.observed_msi() {event.wait(observed,deadline);}
        } else {self.relax();}
    }
    fn on_stall(&mut self, sequence: u64, elapsed_ns: u64, _fence: u64, irqs: u64) {
        log_stall_snapshot(
            self.fence,
            self.context,
            self.ct,
            self.registers,
            self.held_wake,
            self.records,
            sequence,
            elapsed_ns / 1_000_000,
            irqs,
            self.route.binding.count(),
            self.interrupts.observed_msi(),
            self.interrupts.owned_pipes(),
        );
    }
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
    let mut interrupts=crate::intel_irq::Interrupts::new(route.binding.count());
    let execution=(||{
        crate::intel_irq::arm(&mut bus).map_err(Error::Irq)?;
        let mut receipts=[Receipt::default();3];let mut first_schedule=None;
        for index in 0..3 {
            let mut tlb=None;let mut disabled=None;
            if index>0 {
                let target=if index==1{memory.alternate.address()}else{memory.completion.address()};
                let root=memory.ppgtt.address().get();
                let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
                let mut updater=PpgttIo{tables:&mut memory.ppgtt,ct:&mut memory.ct,
                    queue,registers:&mut bus,send:&mut send,recv:&mut recv,out:&mut out,already_disabled:false,held_wake:None};
                let (disable_reply,invalidated)=memory.ppgtt_updates.replace(&mut updater,
                    memory.ppgtt_staging.as_bytes_mut(),root,&[
                        crate::intel_ppgtt::Mapping{gpu:0x100000,dma:target.get(),bytes:4096,writable:true,pat:3},
                        crate::intel_ppgtt::Mapping{gpu:0x101000,dma:memory.batch.address().get(),bytes:4096,writable:false,pat:3},
                        crate::intel_ppgtt::Mapping{gpu:0x102000,dma:memory.scratch.address().get(),bytes:4096,writable:false,pat:2},
                    ],None).map_err(|error|match error {
                        crate::intel_ppgtt::UpdateError::Lost=>Error::Io(HostError::Denied),
                        crate::intel_ppgtt::UpdateError::Build(error)=>Error::Ppgtt(error),
                        crate::intel_ppgtt::UpdateError::Io(error)=>error,
                    })?;
                tlb=Some(invalidated);disabled=disable_reply;
            }
            memory.batch.before_doorbell();
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut io=RcsIo{pci_id:memory.pci_id,ring:&mut memory.ring,context:&mut memory.context,
                fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,
                registers:&mut bus,route:&route,interrupts:&mut interrupts,send:&mut send,recv:&mut recv,out:&mut out,
                irq_event:None,
                first:index==0,resume:true,held_wake:None,records:None};
            let value=0x51c0ffee+index as u64;
            let fence=memory.ledger.submit(RCS,[]).ok_or(HostError::NoMemory)?;
            let result=memory.rcs_queue.execute(&mut io,0x101000+index as u64*64,0x07400000,value);
            let completed=match result {
                Ok(receipt)=>receipt,
                Err(crate::intel_rcs::Error::Io(error))=>return Err(error),
                Err(crate::intel_rcs::Error::Protocol(crate::intel_rcs::Failure::Timeout{fence,..}))=>{
                    return Err(completion_snapshot(memory,&mut bus,value as u32,fence as u32,(fence>>32) as u32,0)?);
                },
                Err(crate::intel_rcs::Error::Protocol(error))=>return Err(Error::Rcs(error)),
            };
            memory.ledger.advance(RCS,fence)?;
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
            let mut io=RcsIo{pci_id:memory.pci_id,ring:&mut memory.ring,context:&mut memory.context,
                fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,
                registers:&mut bus,route:&route,interrupts:&mut interrupts,send:&mut send,recv:&mut recv,out:&mut out,
                irq_event:None,
                first:false,resume:false,held_wake:None,records:None};
            let sequence=(1u64<<32)+index+1;
            let fence=memory.ledger.submit(RCS,[]).ok_or(HostError::NoMemory)?;
            let receipt=memory.rcs_queue.execute(&mut io,0x101080,0x07400000,sequence)
                .map_err(|error|match error {
                    crate::intel_rcs::Error::Io(error)=>error,
                    crate::intel_rcs::Error::Protocol(error)=>Error::Rcs(error),
                })?;
            memory.ledger.advance(RCS,fence)?;
            if receipt.tail<stream.tail{stream.wraps+=1;}
            stream.count+=1;stream.sequence=receipt.sequence;stream.tail=receipt.tail;
            // SAFETY: exact GPU fence/IRQ retired this batch and its caches.
            let observed=unsafe{memory.completion.read_u32(8)}.map_err(Error::Mapping)?;
            if unsafe{memory.fence.read_u64(128)}.map_err(Error::Mapping)?!=sequence || observed!=0xba7c0003{return Err(Error::Io(HostError::Denied));}
        }
        {
            let queue=memory.ct_queue.as_mut().ok_or(Error::Io(HostError::Denied))?;
            let mut io=RcsIo{pci_id:memory.pci_id,ring:&mut memory.ring,context:&mut memory.context,
                fence:&memory.fence,hwsp:&memory.hwsp,ct:&mut memory.ct,queue,
                registers:&mut bus,route:&route,interrupts:&mut interrupts,send:&mut send,recv:&mut recv,out:&mut out,
                irq_event:None,
                first:false,resume:false,held_wake:None,records:None};
            let first=stream.sequence+1;
            // One terminal IRQ retires this pair of immutable batches.
            let fence=memory.ledger.submit(RCS,[]).ok_or(HostError::NoMemory)?;
            memory.rcs_queue.submit_prefix(&mut io,0x101000,0x07400040,first)
                .and_then(|()|memory.rcs_queue.execute(&mut io,0x101080,0x07400000,first+1))
                .map_err(|error|match error {
                    crate::intel_rcs::Error::Io(error)=>error,
                    crate::intel_rcs::Error::Protocol(error)=>Error::Rcs(error),
                })?;
            memory.ledger.advance(RCS,fence)?;
            // SAFETY: both immutable GPU batches retired before the final IRQ.
            if unsafe{memory.fence.read_u64(64)}.map_err(Error::Mapping)?!=first ||
                unsafe{memory.completion.read_u32(8)}.map_err(Error::Mapping)?!=0xba7c0003 {
                return Err(Error::Io(HostError::Denied));
            }
        }
        Ok(Execution{scheduled:first_schedule.ok_or(Error::Io(HostError::Denied))?,
            low:receipts[0].value,high:receipts[0].high,
            log_pending:memory.ct_queue.as_ref().ok_or(Error::Io(HostError::Denied))?.log_pending(),
            irq_count:receipts[0].irq_count,irq_identity:receipts[0].identity,
            repeated:[receipts[1],receipts[2]],first_batch:receipts[0].batch_value,stream})
    })();
    let masked=crate::intel_irq::mask(&mut bus).map_err(Error::Irq);
    let disabled=device.disable_msi(route).map_err(Error::Io);
    let result=execution.inspect_err(|_|memory.ledger.poison())?;masked?;disabled?;Ok(result)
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
                let (context_tail, ct_head, ct_tail, g2h) = unsafe {
                    let context_tail = memory.context.read_u32(4096+7*4).map_err(Error::Mapping)?;
                    let ct_head = memory.ct.read_u32(ct_setup::H2G_DESCRIPTOR).map_err(Error::Mapping)?;
                    let ct_tail = memory.ct.read_u32(ct_setup::H2G_DESCRIPTOR+4).map_err(Error::Mapping)?;
                    let mut g2h = [0; 10];
                    g2h[0] = memory.ct.read_u32(ct_setup::G2H_DESCRIPTOR).map_err(Error::Mapping)?;
                    g2h[1] = memory.ct.read_u32(ct_setup::G2H_DESCRIPTOR+4).map_err(Error::Mapping)?;
                    if g2h[0] < 4096 && g2h[1] < 4096 {
                        let count = ((g2h[1] + 4096 - g2h[0]) % 4096).min(8);
                        for index in 0..count as usize {
                            let slot = (g2h[0] as usize + index) % 4096;
                            g2h[index + 2] = memory.ct.read_u32(ct_setup::G2H_RING + slot * 4).map_err(Error::Mapping)?;
                        }
                    }
                    (context_tail, ct_head, ct_tail, g2h)
                };
                Ok(Error::Completion{expected:value,low,high,batch:batch_value,context_tail,ct_head,ct_tail,g2h,registers})
}

fn log_stall_snapshot(
    fence: &dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    context: &dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    ct: &dma::DeviceBuffer<'static, 'static, 'static, 'static>,
    bus: &mut Registers<'_>,
    held: Option<&gt::RenderWake>,
    records: Option<&[owner::Record]>,
    seq: u64,
    elapsed_ms: u64,
    irqs: u64,
    msi: u64,
    observed_msi: u64,
    pipes: u8,
) {
    let (regs, mcr) = gt::RenderWake::with(held, bus, |bus| {
        let mut v = [0u32; 9];
        for (i, r) in [0x2034, 0x2030, 0x2074, 0x205c, 0x2068, 0x206c, 0x190008, 0x190010, 0x190018].into_iter().enumerate() {
            v[i] = bus.read(r).map_err(gt::Error::Io)?;
        }
        let mcr = gt::read_mcr_unicast(bus, [0x666c, 0x7100, 0x7104, 0x7108, 0xe160, 0xe164, 0xceb8, 0xcebc, 0xcec4])
            .unwrap_or([0; 9]);
        Ok((v, mcr))
    }).unwrap_or(([0; 9], [0; 9]));
    let acthd = (u64::from(regs[3]) << 32) | u64::from(regs[2]);
    // SAFETY: read-only coherent status snapshots for stall diagnostics.
    let (f0, f64, started, ctx_tail, h2g_h, h2g_t, g2h_h, g2h_t, g2h_w, batch_words, batch_pat) = unsafe {
        let g2h_h = ct.read_u32(ct_setup::G2H_DESCRIPTOR).unwrap_or(0);
        let g2h_t = ct.read_u32(ct_setup::G2H_DESCRIPTOR + 4).unwrap_or(0);
        let mut g2h_w = [0u32; 4];
        if g2h_h < 4096 && g2h_t < 4096 {
            let count = ((g2h_t + 4096 - g2h_h) % 4096).min(4) as usize;
            for i in 0..count {
                let slot = (g2h_h as usize + i) % 4096;
                g2h_w[i] = ct.read_u32(ct_setup::G2H_RING + slot * 4).unwrap_or(0);
            }
        }
        let mut bw = [0u32; 12];
        let mut bpat = 255u8;
        if let Some(recs) = records {
            if let Some(rec) = recs.iter().find(|r| {
                r.address.is_some_and(|gpu| acthd >= gpu && acthd - gpu < r.buffer.len() as u64)
            }) {
                bpat = rec.pat;
                let base = rec.address.unwrap();
                let off = (acthd - base) as usize;
                let start = off.saturating_sub(24) & !3;
                for i in 0..12 {
                    let at = start + i * 4;
                    if at + 4 <= rec.buffer.len() {
                        bw[i] = rec.buffer.read_u32(at).unwrap_or(0);
                    }
                }
            }
        }
        (
            fence.read_u64(0).unwrap_or(0),
            fence.read_u64(64).unwrap_or(0),
            fence.read_u64(128).unwrap_or(0),
            context.read_u32(4096 + 7 * 4).unwrap_or(0),
            ct.read_u32(ct_setup::H2G_DESCRIPTOR).unwrap_or(0),
            ct.read_u32(ct_setup::H2G_DESCRIPTOR + 4).unwrap_or(0),
            g2h_h,
            g2h_t,
            g2h_w,
            bw,
            bpat,
        )
    };
    crate::application_runtime::log_line(format_args!(
        "AluminOS: diag-gpu-stall t={elapsed_ms}ms seq={seq} irqs={irqs} f0={f0} f64={f64} started={started} head={:#x} tail={:#x} ctx_tail={:#x} acthd={:#x}:{:#x} ipehr={:#x} instdone={:#x} geom={:#x} sc=({:#x},{:#x},{:#x}) samp={:#x} row={:#x} flt=({:#x},{:#x},{:#x}) irq=({:#x},{:#x},{:#x}) h2g={h2g_h}/{h2g_t} g2h={g2h_h}/{g2h_t}:{g2h_w:x?} msi={msi}/{observed_msi} pipes={pipes:#x} bb(pat={batch_pat})={batch_words:x?}",
        regs[0], regs[1], ctx_tail, regs[3], regs[2], regs[4], regs[5], mcr[0], mcr[1], mcr[2], mcr[3], mcr[4], mcr[5], mcr[6], mcr[7], mcr[8], regs[6], regs[7], regs[8]
    ));
}

/// Retire the single diagnostic context after its completed command and IRQ.
/// This is not a reset receipt: GuC/CTB and all backing stay retained.
pub fn retire_rcs(memory:&mut Memory,device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost)->Result<[crate::intel_guc_transport::Reply;2],Error>{
    if !memory.domain.belongs_to(device) || memory.render_lost || !memory.rcs_registered || memory.retirement_attempted {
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
        let mut io=CtIo{notify:crate::intel_guc_mmio::NOTIFY,memory:&mut memory.ct,registers:bus};
        result=Some((||{
            let disabled=match memory.owner_disabled.take(){Some(reply)=>reply,None=>queue.disable(&mut io,1,&mut send,&mut recv,&mut out)?};
            let retired=queue.deregister(&mut io,1,&mut send,&mut recv,&mut out)?;
            Ok([disabled,retired])
        })());
        Ok(())
    }).map_err(Error::Wake)?;
    let replies=result.ok_or(Error::Io(HostError::Denied))?.map_err(Error::Ct)?;
    if memory.vcs_sequence != 0 {
        disable_vcs(memory, &mut bus, &mut send, &mut recv, &mut out)?;
        let mut queue = memory.media_queue.take().ok_or(Error::Io(HostError::Denied))?;
        gt::with_forcewake(&mut MediaRegisters(&mut bus), |registers| {
            let mut io = CtIo { memory: &mut memory.media_ct, registers: registers.0, notify: crate::intel_guc_mmio::MEDIA_NOTIFY };
            Ok(queue.deregister(&mut io, 1, &mut send, &mut recv, &mut out))
        }).map_err(Error::Wake)?.map_err(Error::Ct)?;
    }
    memory.rcs_registered=false;
    // Both contexts are gone. GuC still owns the CT rings and the GGTT,
    // so freeze admission now and defer cancellation/reuse to a fresh FLR.
    if let Some(q)=memory.ct_queue.as_mut(){q.quarantine();}
    if let Some(q)=memory.media_queue.as_mut(){q.quarantine();}
    memory.ledger.poison();
    Ok(replies)
}

#[path="intel_owner.rs"]
pub mod owner;

/// Selected hardware retained across boot into the ordinary native runtime.
/// Capture board routing before any reset of the display function.
pub fn firmware_connectors(host: &crate::acpi_host::BootstrapHost, asls: u32)
    -> Result<alloc::vec::Vec<aluminos_display::intel_vbt::Connector>, HostError>
{
    let mut opregion = [0; 0x400];
    host.copy_firmware_nvs(u64::from(asls), &mut opregion)?;
    let range = aluminos_display::intel_vbt::raw_vbt_range(u64::from(asls), &opregion)
        .ok_or(HostError::Unsupported)?;
    let len = (range.end - range.start).min(u64::from(u16::MAX)) as usize;
    let mut bytes = alloc::vec![0; len];
    host.copy_firmware_nvs(range.start, &mut bytes)?;
    Ok(aluminos_display::intel_vbt::connectors(&bytes).ok_or(HostError::Invalid)?.collect())
}

pub(crate) struct DisplayPortSink {
    selected: usize,
    connection: Option<crate::intel_dp_aux::Connection>,
    pub port: crate::intel_dp_aux::Port,
    pub dvo_port: u8,
    pub link: aluminos_display::displayport::Link,
    pub modes: alloc::vec::Vec<display_timing::DpMode>,
}

impl DisplayPortSink {
    pub(crate) fn pipe(&self)->Option<display_timing::Pipe> {self.connection.as_ref()?.pipe()}
    pub(crate) fn selected_mode(&self)->display_timing::DpMode {self.modes[self.selected]}
    pub(crate) fn refresh_modes(&self) -> impl Iterator<Item=(usize,u32)> + '_ {
        let current=self.modes[self.selected].mode;
        self.modes.iter().enumerate().filter_map(move |(index,candidate)| {
            let mode=candidate.mode;
            if (mode.width,mode.height)!=(current.width,current.height) {return None;}
            Some((index,mode.refresh_millihz()?))
        })
    }
    pub(crate) fn active(&self) -> bool {
        self.connection.as_ref().is_some_and(|c| c.stream_running())
    }
    pub(crate) fn arm(&mut self, device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost,address:u32,damage:&aluminos_scene::DamageRegion)->Result<(),crate::intel_c10_bus::Error<Fault>> {
        let mut bus=Registers{device,host,window:None,base:0,pending_reads:0};
        self.connection.as_mut().ok_or(crate::intel_c10_bus::Error::Active)?.arm_linear_damage(&mut bus,&self.modes[self.selected],address,damage)
    }
    pub(crate) fn poll_for(device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost,pipe:display_timing::Pipe,address:u32,display30:bool)->Result<Option<u64>,crate::intel_c10_bus::Error<Fault>> {
        let mut bus=Registers{device,host,window:None,base:0,pending_reads:0};
        crate::intel_dp_aux::Connection::poll_linear_for(&mut bus,pipe,address,display30)
    }
    pub(crate) fn release_wakelock(device:&'static crate::pci_device::Device<'static>,
        host:&'static crate::acpi_host::BootstrapHost,display30:bool) {
        let mut bus=Registers{device,host,window:None,base:0,pending_reads:0};
        let _ = crate::intel_dmc::release_wakelock(&mut bus, display30);
    }
    /// Both buffers stay bound while changing refresh at the same resolution.
    /// The compositor supplies the GGTT address of its last presented buffer.
    pub(crate) fn select_refresh(&mut self, device: &'static crate::pci_device::Device<'static>,
        host: &'static crate::acpi_host::BootstrapHost, index: usize, address: u32, ledger:&Ledger)
        -> Result<(), crate::intel_dp_aux::TrainFault<Fault>> {
        use crate::intel_dp_aux::TrainFault;
        let previous = self.modes[self.selected];
        let requested = *self.modes.get(index).ok_or(TrainFault::Configuration)?;
        if requested.mode.width != previous.mode.width || requested.mode.height != previous.mode.height
            || address == 0 || address & 4095 != 0 { return Err(TrainFault::Configuration); }
        let connection = self.connection.as_mut().filter(|c| c.stream_running()).ok_or(TrainFault::Configuration)?;
        if index == self.selected { return Ok(()); }
        // Both the requested mode and rollback latch the same retained BO.
        let head=connection.pipe().ok_or(TrainFault::Configuration)?.index() as usize;
        let flip=ledger.present(head,address).ok_or(TrainFault::Configuration)?;
        let mut bus = Registers { device, host, window:None, base:0, pending_reads:0 };
        let mut apply = |mode: &display_timing::DpMode| {
            let period = connection.retime_stream(&mut bus,mode)?;
            connection.present_linear(&mut bus,mode,address).map_err(TrainFault::Phy)?;
            Ok(period)
        };
        match apply(&requested) {
            Ok(period) => {
                if !ledger.ack(flip,address){return Err(TrainFault::Configuration);}
                self.selected = index;
                crate::application_runtime::record(format_args!("Intel DP port={} mode={}x{} refresh-millihz={:?} vblank-period-us={period}",
                    self.dvo_port,requested.mode.width,requested.mode.height,requested.mode.refresh_millihz()));
                Ok(())
            }
            Err(error) => {
                if let Err(restore) = apply(&previous) {
                    ledger.poison();
                    crate::application_runtime::record(format_args!("Intel DP mode rollback failed {restore:?}"));
                } else {
                    ledger.ack(flip,address);
                }
                Err(error)
            }
        }
    }
}

pub struct Retained{pub dp_sinks:alloc::vec::Vec<DisplayPortSink>,pub connectors:Option<alloc::vec::Vec<aluminos_display::intel_vbt::Connector>>,pub memory:Memory,pub device:&'static crate::pci_device::Device<'static>,pub host:&'static crate::acpi_host::BootstrapHost}

/// MTL's PCH GMBUS lies in the always-on display domain. Only the existing
/// exclusive PCI owner may access it; this does not grant scanout DMA or PHY
/// authority. No GT forcewake request substitutes for a display power lease.
pub fn read_display_edid_block(gpu:&Retained,pin:u8,block:u8)
    -> Result<[u8;128],crate::intel_gmbus::Error<Fault>> {
    if !gpu.memory.domain.belongs_to(gpu.device) {
        return Err(crate::intel_gmbus::Error::Io(Fault::from(HostError::Denied)));
    }
    let mut bus=Registers{device:gpu.device,window:None,base:0,pending_reads:0,host:gpu.host};
    crate::intel_gmbus::read_block(&mut bus,pin,block)
}

type Scanout = [dma::DeviceBuffer<'static,'static,'static,'static>; 2];

pub struct Display {
    ledger:Arc<Ledger>,
    pci_id: u16,
    surfaces: Scanout,
    device: &'static crate::pci_device::Device<'static>,
    host: &'static crate::acpi_host::BootstrapHost,
}

impl Retained {
    pub(crate) fn discover_type_c(&mut self) {
        self.dp_sinks.clear();
        let display30 = crate::intel_gpu::is_panther_lake(self.memory.pci_id);
        let fallback_edp = [aluminos_display::intel_vbt::Connector {
            device_type: 0x1806,
            dvo_port: 10,
            ddc_pin: 0,
            aux_channel: 0x40,
            legacy_tc: false,
            lane_reversal: false,
        }];
        let connectors: &[aluminos_display::intel_vbt::Connector] = match self.connectors.as_deref() {
            Some(list) => list,
            None if display30 => &fallback_edp,
            None => return,
        };
        let mut bus = Registers { device:self.device, host:self.host, window:None, base:0, pending_reads:0 };
        for c in connectors {
            let Some(port) = crate::intel_dp_aux::Port::from_vbt_for(c.dvo_port, c.aux_channel, c.legacy_tc, display30)
                .map(|p| p.with_lane_reversal(c.lane_reversal)) else { continue; };
            let result = port.with_sink(&mut bus, |bus, connection| {
                let base = port.edid_block(bus,0)?;
                if base[126] >= 16 { return Err(crate::intel_dp_aux::Error::Size); }
                let mut bytes = alloc::vec::Vec::from(base);
                for block in 1..=base[126] { bytes.extend_from_slice(&port.edid_block(bus,block)?); }
                let edid = aluminos_display::edid::Edid::parse(&bytes).map_err(|_| crate::intel_dp_aux::Error::Unavailable)?;
                let link = connection.link()
                    .ok_or(crate::intel_dp_aux::Error::Unavailable)?;
                let modes = display_timing::dp_modes(edid.preferred.into_iter().chain(edid.detailed)
                    .chain(edid.cta), edid.preferred, link, Some(120_000));
                Ok(DisplayPortSink { selected:0, connection:None, port, dvo_port:c.dvo_port, link, modes })
            });
            match result {
                Ok(Some(sink)) => {
                    crate::application_runtime::record(format_args!("Intel DP port={} aux={:#x} reversed={} link={:?} modes={:?}",
                        sink.dvo_port, c.aux_channel, c.lane_reversal, sink.link, sink.modes.iter().map(|m| (m.mode.width,m.mode.height,m.mode.refresh_millihz())).collect::<alloc::vec::Vec<_>>()));
                    self.dp_sinks.push(sink);
                }
                Err(error) => crate::application_runtime::record(format_args!("Intel DP port={} aux={:#x} probe failed={error:?}",c.dvo_port,c.aux_channel)),
                Ok(None) => crate::application_runtime::record(format_args!("Intel DP port={} no HPD legacy={} PCH={:?} PICA={:?}",c.dvo_port,c.legacy_tc,bus.read(0xc4000),bus.read(0x16fe50))),
            }
        }
    }

    pub(crate) fn start_secondary_link(&mut self) {
        let mut bus = Registers { device:self.device, host:self.host, window:None, base:0, pending_reads:0 };
        for sink in &mut self.dp_sinks {
            if sink.connection.is_some() || sink.modes.is_empty() {continue;}
            Self::try_dp_link(sink,&mut bus);
            // A successful link, or one whose rollback failed, retains ownership.
            if sink.connection.is_some() {break;}
        }
    }

    fn try_dp_link(sink:&mut DisplayPortSink,bus:&mut Registers<'_>) {
        let dfsm=match bus.read(0x51000) {
            Ok(value)=>value,
            Err(error)=>{
                crate::application_runtime::record(format_args!("Intel display fuse read failed {error:?}"));
                return;
            }
        };
        let mut connection = match sink.port.connect(bus) {
            Ok(Some(port)) => port,
            Ok(None) => return,
            Err(e) => { crate::application_runtime::record(format_args!("Intel DP reconnect failed {e:?}")); return; }
        };
        let pipe=display_timing::Pipe::available(dfsm).find(|pipe| {
            let offset=pipe.offset();
            matches!(bus.read(0x70008+offset),Ok(v) if v & (3<<30)==0)
                && matches!(bus.read(0x70180+offset),Ok(v) if v & (1<<31)==0)
                && matches!(bus.read(0x46140+4*pipe.index()),Ok(v) if v & 0xf0000000==0)
        });
        let Some(pipe)=pipe else {
            let result=connection.release(bus);
            if result.is_err() {sink.connection=Some(connection);}
            crate::application_runtime::record(format_args!("Intel DP no idle pipe port={} release={result:?}",sink.dvo_port));
            return;
        };
        let result = connection.train_stream(bus, pipe, &sink.modes[sink.selected]);
        crate::application_runtime::record(format_args!("Intel DP port={} training={result:?}",sink.dvo_port));
        let stream = result.and_then(|()| connection.start_stream(bus)
            .map_err(|e| aluminos_display::displayport::TrainingError::Port(crate::intel_dp_aux::TrainFault::Phy(e))));
        crate::application_runtime::record(format_args!("Intel DP port={} vblank-period-us={stream:?}",sink.dvo_port));
        if stream.is_err() {
            let cleanup=connection.stop_transport(bus).map_err(crate::intel_dp_aux::TrainFault::Phy)
                .and_then(|()|connection.release(bus).map_err(crate::intel_dp_aux::TrainFault::Aux));
            match cleanup {
                Ok(())=>return,
                Err(error)=>crate::application_runtime::record(format_args!("Intel DP cleanup failed port={} {error:?}",sink.dvo_port)),
            }
        }
        sink.connection=Some(connection);
    }

    pub(crate) fn start_primary_dp(&mut self)->Option<(display_timing::DpMode,BrowserScanout)> {
        // AUX and hotplug status reads require a live display core. The
        // HDMI-first path already holds this lease when it probes its peers.
        let mut scanout=self.take_display()?.prepare_dp().inspect_err(|error|
            crate::application_runtime::record(format_args!("Intel DP display preparation failed={error:?}"))).ok()?;
        self.discover_type_c();
        let pixel_clock=self.dp_sinks.iter().flat_map(|sink|sink.modes.iter())
            .map(|mode|mode.mode.pixel_clock_hz).max();
        if let Some(hz)=pixel_clock {
            if let Err(error)=scanout.clock.configure_idle_pipe(&mut scanout.output.registers(),hz) {
                crate::application_runtime::record(format_args!("Intel DP core clock for {hz} Hz failed: {error:?}"));
                self.return_display(scanout.stop());
                return None;
            }
        }
        self.start_secondary_link();
        if let Some(index)=self.dp_sinks.iter().position(DisplayPortSink::active) {
            let sink=self.dp_sinks.remove(index);
            let mode=sink.modes[sink.selected];
            scanout.dp=Some(sink);
            Some((mode,scanout))
        } else {
            self.return_display(scanout.stop());
            None
        }
    }

    pub(crate) fn stop_secondary_link(&mut self) -> Result<(), crate::intel_dp_aux::TrainFault<Fault>> {
        let mut bus = Registers { device:self.device, host:self.host, window:None, base:0, pending_reads:0 };
        for sink in &mut self.dp_sinks {
            if let Some(connection) = &mut sink.connection {
                connection.stop_transport(&mut bus).map_err(crate::intel_dp_aux::TrainFault::Phy)?;
                connection.release(&mut bus).map_err(crate::intel_dp_aux::TrainFault::Aux)?;
                sink.connection = None;
            }
        }
        Ok(())
    }

    pub(crate) fn service_power_sample(&self) {
        sample_if_requested(&mut Registers { device:self.device, host:self.host, window:None, base:0, pending_reads:0 });
    }
    pub fn take_display(&mut self) -> Option<Display> {
        if !self.memory.domain.belongs_to(self.device) { return None; }
        Some(Display { ledger:self.memory.ledger.clone(), pci_id: self.memory.pci_id, surfaces:self.memory.scanout.take()?, device:self.device, host:self.host })
    }

    pub fn return_display(&mut self, display:Display) {
        assert!(self.memory.scanout.replace(display.surfaces).is_none());
    }
}

/// Display state retained between browser compositor submissions. Each operation
/// borrows BAR0 only for the duration of its register transaction.
pub struct BrowserScanout {
    output:Display,
    power:crate::intel_display_power::Power,
    clock:crate::intel_display_power::CoreClock,
    dbuf:crate::intel_display_power::Dbuf,
    phy:Option<crate::intel_c10_bus::PhyState>,
    back:usize,
    desktop_surface:Option<(u32,u32)>,
    direct:Option<Flip>,
    crc:Option<PipeCrc>,
    pub(crate) dp:Option<DisplayPortSink>,
}

const FIFO_UNDERRUN: u32 = 1 << 31;

struct PipeCrc {
    saved_mask:u32, saved_enable:u32,
    saved:u32, until:u64, last_frame:u32, observed:u32, missed:u32,
    values:alloc::collections::BTreeMap<u32,u32>,
    transitions: alloc::vec::Vec<(u32,u32,u32)>,
    previous: Option<(u32,u32)>,
}

impl Display {
    fn registers(&self)->Registers<'static> {
        Registers{device:self.device,window:None,base:0,pending_reads:0,host:self.host}
    }

    fn prepare_dp(self)->Result<BrowserScanout,crate::intel_display_power::Error<Fault>> {
        let mut bus=self.registers();
        let display30 = crate::intel_gpu::is_panther_lake(self.pci_id);
        let power=crate::intel_display_power::Power::acquire(&mut bus)?;
        if display30 {
            let loaded = crate::intel_dmc::load_xe3lpd(
                &mut bus,
                crate::intel_guc_firmware::pinned_xe3lpd_dmc(),
            )
            .map_err(crate::intel_display_power::Error::Io)?;
            crate::application_runtime::record(format_args!("Intel Xe3LPD DMC loaded={loaded}"));
        }
        let clock=crate::intel_display_power::CoreClock::acquire_for(&mut bus,&power,display30)?;
        // Single-pipe Display 30 (eDP) joins both DBUF banks (3986 blocks) like
        // Linux xe/i915 for deeper memory/fabric sleep; MTL DP keeps independent banks.
        let dbuf=power.stage_dbuf_for(&mut bus,!display30,display30)?;
        Ok(BrowserScanout{output:self,power,clock,dbuf,phy:None,back:1,desktop_surface:None,direct:None,crc:None,dp:None})
    }

    pub fn start_browser(mut self,timings:display_timing::Timings,pll:&display_timing::HdmiPll)->BrowserScanout {
        assert!(timings.fits_scanout(),"Intel browser scanout extent");
        let mut bus=self.registers();
        let power=crate::intel_display_power::Power::acquire(&mut bus).expect("Intel display power");
        let clock=crate::intel_display_power::CoreClock::acquire(&mut bus,&power).expect("Intel display clock");
        power.program_pipe(&mut bus,display_timing::Pipe::A,timings).expect("Intel pipe timing");
        let live = bus.read(0x16fe50).expect("Intel Type-C live status");
        let dual_pipe = live != u32::MAX && live & 0xf0000 != 0;
        let dbuf=power.stage_dbuf(&mut bus,dual_pipe).expect("Intel display buffer");
        power.stage_primary_surface(&mut bus,timings).expect("Intel primary surface");
        // The plane is disabled here. Discard the boot qualification pattern
        // before the output is enabled for the first browser frame.
        let black=alloc::vec![0;display_timing::SCANOUT_BYTES];
        unsafe {self.surfaces[0].write_owned_nonsnooping(0,&black)}.expect("clear Intel output");
        let mut phy=crate::intel_c10_bus::Phy::new(&mut bus,&power).expect("Intel HDMI PHY");
        phy.ready().expect("Intel PHY ready");
        phy.program_hdmi(pll).expect("Intel HDMI PLL");
        pll.verify(&phy.snapshot().expect("Intel PLL snapshot")).expect("Intel PLL readback");
        phy.start_hdmi_clock(pll).expect("Intel HDMI clock");
        phy.route_transcoder_a_clock().expect("Intel HDMI clock route");
        phy.start_transcoder(timings).expect("Intel HDMI transcoder");
        phy.enable_d2d().expect("Intel display link");
        phy.set_hdmi_signal_levels().expect("Intel HDMI levels");
        phy.enable_hdmi_port().expect("Intel HDMI output");
        let flip=self.ledger.present(0,display_timing::SCANOUT_GGTT).expect("Intel boot surface");
        phy.arm_primary(timings).expect("Intel HDMI primary latch");
        self.ledger.ack(flip,display_timing::SCANOUT_GGTT);
        let phy=Some(phy.suspend());
        BrowserScanout{output:self,power,clock,dbuf,phy,back:1,desktop_surface:None,direct:None,crc:None,dp:None}
    }
}

impl BrowserScanout {
    pub(crate) fn ledger(&self)->Arc<Ledger>{self.output.ledger.clone()}

    fn present_sync<T>(&mut self,address:u32,
        publish:impl FnOnce(&mut Self)->Result<T,crate::intel_c10_bus::Error<Fault>>)
        ->Result<T,crate::intel_c10_bus::Error<Fault>> {
        use crate::intel_c10_bus::Error;
        let head=self.connector().1 as usize;
        let flip=self.output.ledger.present(head,address).ok_or(Error::Active)?;
        let result=publish(self).inspect_err(|_|self.output.ledger.poison())?;
        if !self.output.ledger.ack(flip,address){return Err(Error::Active);}
        Ok(result)
    }

    /// Direct presentation requires an active plane owner.
    pub(crate) fn supports_direct_tile4(&self) -> bool { self.phy.is_some() || self.dp.as_ref().is_some_and(DisplayPortSink::active) }

    pub(crate) fn connector(&self)->(u32,u32) {
        self.dp.as_ref().map_or((1<<1,0),|sink|(1<<sink.dvo_port,sink.pipe().expect("active DP transport").index()))
    }

    pub(crate) fn poll_pipe_crc(&mut self, now:u64)->Result<bool,Fault> {
        let pipe=self.connector().1;
        let offset=pipe*0x1000;
        let display30 = crate::intel_gpu::is_panther_lake(self.output.pci_id);
        let mut bus=self.output.registers();
        crate::intel_dmc::with_wakelock(&mut bus, display30, |bus| {
            let irq_offset=pipe*16;
            let control=0x60050+offset;
            let frame_reg=0x70040+offset;
            let frame=bus.read(frame_reg)?;
            if self.crc.is_none() {
                let saved=bus.read(control)?;
                let saved_mask=bus.read(0x44404+irq_offset)?;
                let saved_enable=bus.read(0x4440c+irq_offset)?;
                // The display owner polls the sticky identity. Leave GT MSI delivery alone.
                bus.write(0x4440c+irq_offset,saved_enable & !FIFO_UNDERRUN)?;
                bus.write(0x44404+irq_offset,saved_mask & !FIFO_UNDERRUN)?;
                bus.write(control,0xc0000000)?;
                self.crc=Some(PipeCrc{saved,saved_mask,saved_enable,until:now+10_000_000_000,last_frame:frame,observed:0,
                    missed:0,values:Default::default(),transitions:Default::default(),previous:None});
                return Ok(false);
            }
            let capture=self.crc.as_mut().unwrap();
            if now>=capture.until {
                let identity=bus.read(0x44408+irq_offset)?;
                bus.write(control,capture.saved)?;
                crate::intel_irq::restore_bits(bus,0x44404+irq_offset,FIFO_UNDERRUN,capture.saved_mask)?;
                bus.write(0x44408+irq_offset,identity & FIFO_UNDERRUN)?;
                crate::intel_irq::restore_bits(bus,0x4440c+irq_offset,FIFO_UNDERRUN,capture.saved_enable)?;
                let link=self.dp.as_ref().and_then(|s|s.connection.as_ref()).map(|c|c.symbol_errors(bus));
                crate::application_runtime::record(format_args!("Intel pipe CRC frames={} missed={} pipe-identity={identity:#x} values={:x?} DP-symbol-errors={link:?}",
                    capture.observed,capture.missed,capture.values));
                crate::application_runtime::record(format_args!("Intel pipe transitions (frame,CRC,live)={:x?}",capture.transitions));
                self.crc=None;
                return Ok(true);
            }
            if frame!=capture.last_frame {
                let crc=bus.read(0x60064+offset)?;
                let live=bus.read(0x701ac+offset)?;
                if bus.read(frame_reg)?==frame {
                    if capture.previous!=Some((crc,live)) {
                        if capture.transitions.len()<96 {capture.transitions.push((frame,crc,live));}
                        capture.previous=Some((crc,live));
                    }
                    capture.missed+=frame.wrapping_sub(capture.last_frame)-1;
                    capture.last_frame=frame;
                    capture.observed+=1;
                    if capture.values.len()<32 || capture.values.contains_key(&crc) {
                        *capture.values.entry(crc).or_default()+=1;
                    }
                }
            }
            Ok(false)
        })
    }

    pub(crate) fn desktop_presented(&mut self, address:u32, pitch:u32) {
        self.desktop_surface=Some((address,pitch));
    }

    pub(crate) fn restore_after_application(&mut self)->Result<(),crate::intel_c10_bus::Error<Fault>> {
        if let Some((address,pitch))=self.desktop_surface {
            self.flip_linear(address,pitch).map(|_|())
        } else if self.dp.is_some() {
            self.present_sync(0,|s|s.dp.as_mut().and_then(|sink|sink.connection.as_mut())
                .ok_or(crate::intel_c10_bus::Error::Active)?.retire_plane(&mut s.output.registers()))
        } else {
            self.flip(self.back,false)
        }
    }

    pub fn flip(&mut self,slot:usize,immediate:bool)->Result<(),crate::intel_c10_bus::Error<Fault>> {
        use crate::intel_c10_bus::Error;
        if slot!=self.back {return Err(Error::Active);}
        let address=[display_timing::SCANOUT_GGTT,display_timing::SECOND_SCANOUT_GGTT][slot];
        self.present_sync(address,|s|{
            let mut bus=s.output.registers();
            let mut phy=s.phy.take().ok_or(Error::Active)?.resume(&mut bus,&s.power);
            let result=phy.flip_primary(address,immediate);
            s.phy=Some(phy.suspend());
            result
        })?;
        self.back^=1;
        Ok(())
    }
    pub fn flip_linear(&mut self,base:u32,pitch:u32)->Result<u64,crate::intel_c10_bus::Error<Fault>> {
        self.present_sync(base,|s|{
            if let Some(sink)=&mut s.dp {
                let mode=&sink.modes[sink.selected];
                if mode.pitch!=pitch {return Err(crate::intel_c10_bus::Error::Address);}
                return sink.connection.as_mut().ok_or(crate::intel_c10_bus::Error::Active)?
                    .present_linear(&mut s.output.registers(),mode,base);
            }
            s.flip_mapped(base,crate::intel_c10_bus::PlaneLayout::Linear,pitch,false)?;
            crate::intel_c10_bus::frame_timestamp_ns(&mut s.output.registers(),display_timing::Pipe::A)
        })
    }
    pub fn tile4_flip_step(&mut self,base:u32,pitch:u32,width:u32,height:u32,rgbx:bool,immediate:bool,start:&mut Option<u64>)->Result<bool,crate::intel_c10_bus::Error<Fault>> {
        use crate::intel_c10_bus::Error;
        if start.is_none() {
            let head=self.connector().1 as usize;
            self.direct=Some(self.output.ledger.present(head,base).ok_or(Error::Active)?);
        }
        let flip=self.direct.ok_or(Error::Active)?;
        let live=self.tile4_step(base,pitch,width,height,rgbx,immediate,start)
            .inspect_err(|_|self.output.ledger.poison())?;
        if live {
            if !self.output.ledger.ack(flip,base){return Err(Error::Active);}
            self.direct=None;
        }
        Ok(live)
    }
    fn tile4_step(&mut self,base:u32,pitch:u32,width:u32,height:u32,rgbx:bool,immediate:bool,start:&mut Option<u64>)->Result<bool,crate::intel_c10_bus::Error<Fault>> {
        use crate::intel_c10_bus::{Error,PlaneLayout,PlaneSurface};
        let display30 = crate::intel_gpu::is_panther_lake(self.output.pci_id);
        let mut bus=self.output.registers();
        let live=0x701ac+self.dp.as_ref().and_then(DisplayPortSink::pipe).map_or(0,|pipe|pipe.offset());
        let now=bus.now_ns();
        if let Some(sink)=&mut self.dp {
            crate::intel_dmc::acquire_wakelock(&mut bus, display30).map_err(Error::Io)?;
            if let Some(began)=*start {
                if now.checked_sub(began).ok_or(Error::Clock)? >= 200_000_000 {
                    let observed=bus.read(live).map_err(Error::Io)?;
                    if observed & 0xfffff000 != base {
                        let _ = crate::intel_dmc::release_wakelock(&mut bus, display30);
                        return Err(Error::Timeout{register:live,mask:0xfffff000,expected:base,observed});
                    }
                }
            }
            if start.is_none() {
                let mode=&sink.modes[sink.selected];
                let surface=PlaneSurface{
                    width:if width!=0 {width} else {mode.mode.width},
                    height:if height!=0 {height} else {mode.mode.height},
                    rgbx,
                };
                let conn = sink.connection.as_mut().ok_or(Error::Active)?;
                conn.arm_surface_scaled(
                    &mut bus,mode,base,PlaneLayout::Tile4,pitch,surface,immediate,&aluminos_scene::DamageRegion::Full,
                )?;
                let (cx, cy, cvis) = crate::native_application::direct_cursor_state();
                let _ = conn.sync_cursor(&mut bus, display_timing::CURSOR_GGTT, cx, cy, cvis);
                crate::browser_idle::page_flip();
                *start=Some(now);
            }
            let latched = bus.read(live).map_err(Error::Io)? & 0xfffff000 == base;
            if latched {
                let _ = crate::intel_dmc::release_wakelock(&mut bus, display30);
            }
            return Ok(latched);
        }
        if let Some(began)=*start {
            if now.checked_sub(began).ok_or(Error::Clock)? >=75_000_000 {
                let observed=bus.read(live).map_err(Error::Io)?;
                if observed & 0xfffff000 != base {
                    return Err(Error::Timeout{register:live,mask:0xfffff000,expected:base,observed});
                }
            }
        }
        let mut phy=self.phy.take().ok_or(Error::Active)?.resume(&mut bus,&self.power);
        let result=(||{
            if start.is_none(){
                let (nw,nh)=phy.native_extent();
                let surface=PlaneSurface{
                    width:if width!=0 {width} else {nw},
                    height:if height!=0 {height} else {nh},
                    rgbx,
                };
                phy.arm_surface_scaled(base,PlaneLayout::Tile4,pitch,surface,immediate)?;
                crate::browser_idle::page_flip();
                *start=Some(now);
            }
            phy.poll_surface(base,PlaneLayout::Tile4,pitch)
        })();
        self.phy=Some(phy.suspend());
        result
    }
    fn flip_mapped(&mut self,base:u32,layout:crate::intel_c10_bus::PlaneLayout,pitch:u32,immediate:bool)->Result<(),crate::intel_c10_bus::Error<Fault>> {
        let mut bus=self.output.registers();
        let mut phy=self.phy.take().ok_or(crate::intel_c10_bus::Error::Active)?.resume(&mut bus,&self.power);
        let result=phy.flip_surface(base,layout,pitch,immediate);
        self.phy=Some(phy.suspend());
        result
    }
    pub fn stop(mut self)->Display {
        let pipe=self.connector().1;
        let mut bus=self.output.registers();
        if let Some(crc)=self.crc.take() {
            let irq_offset=pipe*16;
            crate::intel_irq::restore_bits(&mut bus,0x44404+irq_offset,FIFO_UNDERRUN,crc.saved_mask).expect("restore pipe interrupt mask");
            bus.write(0x44408+irq_offset,FIFO_UNDERRUN).expect("retire underrun sample");
            crate::intel_irq::restore_bits(&mut bus,0x4440c+irq_offset,FIFO_UNDERRUN,crc.saved_enable).expect("restore pipe interrupt enable");
            bus.write(0x60050+pipe*0x1000,crc.saved).expect("restore pipe CRC");
        }
        if let Some(mut phy)=self.phy.take().map(|p|p.resume(&mut bus,&self.power)) {
            phy.disable().expect("Intel HDMI retirement");
        }
        if let Some(connection)=self.dp.as_mut().and_then(|s|s.connection.as_mut()) {
            connection.stop_transport(&mut bus).expect("Intel DP retirement");
            connection.release(&mut bus).expect("Intel DP release");
        }
        if crate::intel_gpu::is_panther_lake(self.output.pci_id) {
            let _ = crate::intel_dmc::shutdown(&mut bus);
        }
        self.output.ledger.stop_head(pipe as usize);
        self.power.retire_dbuf(&mut bus,self.dbuf).expect("Intel DBUF retirement");
        self.clock.restore(&mut bus).expect("Intel clock retirement");
        self.power.release(&mut bus).expect("Intel display power release");
        self.output
    }
}

pub fn qualify_display_power(output:&mut Display, timings:crate::intel_display_timing::Timings, image:&crate::intel_display_timing::HdmiPll, pixels:&[u8],
    session: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<(), crate::intel_c10_bus::Error<Fault>>) -> Result<(), crate::intel_c10_bus::Error<Fault>>)
    ->Result<([u32;3],[(u32,u32);11]),crate::intel_display_power::Error<Fault>> {
    use crate::intel_display_power::{self as display,Error};
    let mut bus=Registers{device:output.device,window:None,base:0,pending_reads:0,host:output.host};
    let mut before=[0;3];
    for (out,register) in before.iter_mut().zip([0x45504,0x45404,0x42000]) {
        *out=bus.read(register).map_err(Error::Io)?;
    }
    let owner=display::Power::acquire(&mut bus)?;
    let result=display::snapshot(&mut bus);
    // Read the PHY through its own message protocol while the display lease is
    // held. Opening internal register access does not enable the PLL or port.
    let (locked, programmed) = display::with_core_clock(&mut bus, &owner, |bus, power| {
        power.program_pipe(bus, display_timing::Pipe::A, timings)?;
        let dbuf = power.stage_dbuf(bus,false)?;
        if timings.fits_scanout() {
            power.stage_primary_surface(bus,timings)?;
            let mut frame = alloc::vec![0; display_timing::SCANOUT_BYTES];
            display_timing::expand_anv_frame(pixels, &mut frame);
            // Plane A is disabled and neither scanout allocation is bound to
            // the render engine. The second surface has never been armed.
            unsafe { output.surfaces[1].write_owned_nonsnooping(0, &frame) }
                .map_err(|error| Error::Io(Fault::Dma(error)))?;
            crate::application_runtime::output(b"AluminOS: Intel primary surface 1920x1280 pitch=7680 ggtt=08000000 staged=true\n");
        }
        crate::application_runtime::output(b"AluminOS: Intel pipe A timing readback=verified\n");
        crate::application_runtime::output(b"AluminOS: Intel DBUF slices=4 joined=true primary blocks=4051\n");
        let phy_result = (|| {
            let mut phy = crate::intel_c10_bus::Phy::new(bus, power)?;
            phy.ready()?;
            let snapshot = (|| {
                phy.program_hdmi(image)?;
                let values = phy.snapshot()?;
                image.verify(&values).map_err(|(address, expected, observed)|
                    crate::intel_c10_bus::Error::<Fault>::Readback { address, expected, observed })?;
                let ack = phy.start_hdmi_clock(image)?;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel HDMI PLL clock-khz={} ack={ack:x}\n", image.clock_khz
                ).as_bytes());
                phy.route_transcoder_a_clock()?;
                let pipe = phy.start_transcoder(timings)?;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel transcoder A enabled status={pipe:x}\n"
                ).as_bytes());
                let link = phy.enable_d2d()?;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel HDMI D2D enabled port-buf-ctl1={link:x}\n"
                ).as_bytes());
                phy.set_hdmi_signal_levels()?;
                crate::application_runtime::output(b"AluminOS: Intel HDMI signal levels verified transmitters=4 swing=62\n");
                let active = phy.enable_hdmi_port()?;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel HDMI port B active status={active:x} lanes=4\n"
                ).as_bytes());
                let (first,last,crc) = phy.present_primary_with_pins(timings,
                    |address|output.ledger.present(0,address),|flip,address|output.ledger.ack(flip,address))?;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel primary surface live=08000000 flips=2 second-live=09000000 source=anv-readback frame-first={first} frame-last={last} plane-pipe-crc={crc:x?}\n"
                ).as_bytes());
                // The diagnostic returned to slot zero and observed the next
                // frame boundary. Alternate only after the new surface latches.
                let mut back = 1usize;
                // BAR0 permits one CPU window at a time. ANV needs it for
                // page-table updates and RCS submissions between flips.
                phy.idle_bus().window.take();
                session(&mut |frame| {
                    if frame.len() != display_timing::SCANOUT_BYTES {
                        return Err(crate::intel_c10_bus::Error::Address);
                    }
                    // This serialized owner holds the inactive allocation.
                    unsafe {output.surfaces[back].write_scanout(frame)}
                        .map_err(|e| crate::intel_c10_bus::Error::Io(Fault::Dma(e)))?;
                    let address=[display_timing::SCANOUT_GGTT, display_timing::SECOND_SCANOUT_GGTT][back];
                    let flip=output.ledger.present(0,address).ok_or(crate::intel_c10_bus::Error::Active)?;
                    phy.flip_primary(address,false)?;
                    if !output.ledger.ack(flip,address){return Err(crate::intel_c10_bus::Error::Active);}
                    phy.idle_bus().window.take();
                    back ^= 1;
                    Ok(())
                })?;
                Ok::<_,crate::intel_c10_bus::Error<Fault>>(values)
            })();
            if let Ok(values) = &snapshot {
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel C10 PHY B ready pll-cmn-tx={values:x?}\n"
                ).as_bytes());
            }
            if let Err(ref error) = snapshot {
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel C10 PHY B snapshot error={error:?}\n"
                ).as_bytes());
            }
            phy.disable().inspect_err(|_|output.ledger.poison())?;
            output.ledger.stop_head(0);
            snapshot
        })();
        let message = match phy_result {
            Ok(values) => alloc::format!(
                "AluminOS: Intel C10 PHY B pll-cmn-tx={values:x?} access=restored\n"
            ),
            Err(error) => alloc::format!("AluminOS: Intel C10 PHY B error={error:?}\n"),
        };
        crate::application_runtime::output(message.as_bytes());
        power.retire_dbuf(bus, dbuf)?;
        Ok::<(),Error<Fault>>(())
    })?;
    crate::application_runtime::output(alloc::format!("AluminOS: Intel CDCLK frequency-khz=172800 locked={locked:x} bypass=restored\n").as_bytes());
    let release=owner.release(&mut bus);
    release?;programmed?;let snapshot=result?;
    Ok((before,snapshot))
}
