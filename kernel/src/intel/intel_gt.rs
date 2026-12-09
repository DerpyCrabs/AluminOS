//! Meteor Lake GT forcewake and initial GuC register inspection.
//! Intel MIT intel_uncore.c (__mtl_fw_ranges), intel_gt_regs.h, Linux 7.3.1.
#![forbid(unsafe_code)]
use super::intel_guc_upload::Bus;

pub const REQUEST:u32=0xa188;
pub const ACK:u32=0xdfc;
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E> {Io(E), Clock, Timeout{ack:u32}, SemaphoreTimeout, Address}
#[derive(Debug,PartialEq,Eq)]
pub struct Snapshot {pub status:u32,pub wopcm_size:u32,pub wopcm_offset:u32,pub dma_control:u32}

/// Gen11+ command-stream timestamp clock, per Intel's MIT-licensed
/// intel_gt_clock_utils.c. Caller holds forcewake; never changes the clock.
pub fn timestamp_frequency<B:Bus>(bus:&mut B)->Result<u64,Error<B::Fault>> {
    let mode=bus.read(0xa26c).map_err(Error::Io)?;
    if mode==u32::MAX{return Err(Error::Clock);}
    if mode&1!=0 {
        let value=bus.read(0x44074).map_err(Error::Io)?;
        if value==u32::MAX{return Err(Error::Clock);}
        Ok((((value&0x3ff)+1)*1_000_000+1_000_000/(((value>>12)&15)+1)) as u64)
    }else{
        let value=bus.read(0xd00).map_err(Error::Io)?;
        let frequency=match (value>>3)&7 {
            0=>24_000_000u64,1=>19_200_000,2=>38_400_000,3=>25_000_000,
            _=>return Err(Error::Clock),
        };
        Ok(frequency>>(3-((value>>1)&3)))
    }
}

fn wait<B:Bus>(bus:&mut B,ack_register:u32,set:bool)->Result<(),Error<B::Fault>> {
    let start=bus.now_ns();let mut previous=start;let mut ack=0;
    for _ in 0..100_000 {
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        ack=bus.read(ack_register).map_err(Error::Io)?;
        if (ack&1!=0)==set{return Ok(());}
        if now-start>=50_000_000{return Err(Error::Timeout{ack});}
        bus.relax();
    }
    Err(Error::Timeout{ack})
}

/// Caller exclusively owns the function after FLR, with memory decode enabled
/// and bus mastering disabled. Bit zero is our forcewake request; masked writes
/// preserve other agents' request bits. No command or DMA is started here.
pub fn inspect<B:Bus>(bus:&mut B)->Result<Snapshot,Error<B::Fault>> {
    with_forcewake(bus, |bus| {
        Ok(Snapshot{status:bus.read(0xc000).map_err(Error::Io)?,
            wopcm_size:bus.read(0xc050).map_err(Error::Io)?,
            wopcm_offset:bus.read(0xc340).map_err(Error::Io)?,
            dma_control:bus.read(0xc314).map_err(Error::Io)?})
    })
}

pub fn with_forcewake<B:Bus,T>(bus:&mut B,
    operation:impl FnOnce(&mut B)->Result<T,Error<B::Fault>>) -> Result<T,Error<B::Fault>> {
    with_wake_domain(bus, REQUEST, ACK, operation)
}

/// Holds root GT forcewake for a register transaction. Media has a separate domain.
pub struct RenderWake(());
impl RenderWake {
    pub fn acquire<B:Bus>(bus:&mut B)->Result<Self,Error<B::Fault>> {
        bus.write(REQUEST,(1<<16)|1).map_err(Error::Io)?;
        if let Err(error)=wait(bus,ACK,true) {
            bus.write(REQUEST,1<<16).map_err(Error::Io)?;
            wait(bus,ACK,false)?;
            return Err(error);
        }
        Ok(Self(()))
    }
    pub fn release<B:Bus>(self,bus:&mut B)->Result<(),Error<B::Fault>> {
        bus.write(REQUEST,1<<16).map_err(Error::Io)?;
        wait(bus,ACK,false)
    }
    pub fn with<B:Bus,T>(held:Option<&Self>,bus:&mut B,
        operation:impl FnOnce(&mut B)->Result<T,Error<B::Fault>>)->Result<T,Error<B::Fault>> {
        if held.is_some(){operation(bus)}else{with_forcewake(bus,operation)}
    }
}

fn with_wake_domain<B: Bus, T>(bus: &mut B, request: u32, ack: u32,
    operation: impl FnOnce(&mut B) -> Result<T, Error<B::Fault>>) -> Result<T, Error<B::Fault>> {
    bus.write(request,1<<16).map_err(Error::Io)?;
    wait(bus,ack,false)?;
    let result=(||{
        bus.write(request,(1<<16)|1).map_err(Error::Io)?;
        wait(bus,ack,true)?;
        operation(bus)
    })();
    // A read failure still releases our wake request. Neither failure nor
    // releasing forcewake permits reclaiming any live GPU DMA allocation.
    let release=bus.write(request,1<<16).map_err(Error::Io).and_then(|_|wait(bus,ack,false));
    let snapshot=result?;release?;Ok(snapshot)
}

/// Caller holds GT forcewake and exclusive driver ownership. MTL's semaphore
/// arbitrates with firmware agents too; reads acquire, writing one releases.
/// PAT[2] is uncached, PAT[3] is WB with one-way coherency. GGTT has only two
/// PAT bits and cannot select PAT[4] (two-way coherency).
#[cfg(test)]
pub fn setup_pat<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>> {
    setup_pat_for(bus, 0x7d51)
}

pub fn setup_pat_for<B:Bus>(bus:&mut B, pci_id: u16)->Result<(),Error<B::Fault>> {
    with_multicast(bus, |bus| program_pat_for(bus, pci_id))
}

// Xe-LPM+ exposes the same five policies through ordinary tile-local MMIO.
// On the render GT the caller must select multicast steering first.
#[cfg(test)]
pub fn program_pat<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>> {
    program_pat_for(bus, 0x7d51)
}

pub fn program_pat_for<B:Bus>(bus:&mut B, pci_id: u16)->Result<(),Error<B::Fault>> {
    if pci_id == 0xb080 {
        // Xe3 PAT encoding matching live Panther Lake (8086:b080) silicon,
        // mapped onto AluminOS PAT slots 0..=4:
        //   PAT[0]=0x0c (WB non-coh), PAT[1]=0x3c (UC/WC), PAT[2]=0x3c (UC),
        //   PAT[3]=0x0e (WB 1-way coh), PAT[4]=0x0f (WB 2-way coh).
        for (index, value) in [0x0cu32, 0x3c, 0x3c, 0x0e, 0x0f].into_iter().enumerate() {
            bus.write(0x4800 + index as u32 * 4, value).map_err(Error::Io)?;
        }
        bus.write(0x4820, 0x3e).map_err(Error::Io)?; // XE2_PAT_PTA: L3 UC, L4 UC, 1-way coh
        bus.write(0x47fc, 0x03).map_err(Error::Io)?; // XE2_PAT_ATS
        bus.publish();
        return Ok(());
    }
    for (index,value) in [0,4,12,2,3].into_iter().enumerate() {
        bus.write(0x4800+index as u32*4,value).map_err(Error::Io)?;
    }
    bus.publish();
    Ok(())
}

/// MTL/ARL global MOCS and paired L3 controls. Matches the IP 12.70..12.74
/// hardware table: unused indices 10..13 use cached entry 1. MOCS index 9 is
/// uncached; it is independent of the PTE's PAT index. Caller holds forcewake.
#[cfg(test)]
pub fn setup_mocs<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>>{
    setup_mocs_for(bus, 0x7d51)
}

pub fn setup_mocs_for<B:Bus>(bus:&mut B, pci_id: u16)->Result<(),Error<B::Fault>>{
    if pci_id == 0xb080 {
        // Xe3 global MOCS matching live Panther Lake silicon (no L3CC table on Xe2/Xe3):
        //   [0]=0x0c (obey PAT), [1]=0x10c (L3 WB/L4 UC), [2]=0x130 (L3 UC/L4 WB),
        //   [3]=0x13c (UC), [4..15]=0x100 (L3 WB/L4 WB).
        return with_multicast(bus, |bus| {
            for (index, value) in [
                0x0cu32, 0x10c, 0x130, 0x13c,
                0x100, 0x100, 0x100, 0x100,
                0x100, 0x100, 0x100, 0x100,
                0x100, 0x100, 0x100, 0x100,
            ].into_iter().enumerate() {
                bus.write(0x4000 + index as u32 * 4, value).map_err(Error::Io)?;
            }
            bus.publish();
            Ok(())
        });
    }
    with_multicast(bus,|bus|{
        for (index,value) in [0,0x100,0x100,0x10c,0x100,0x10c,0x100,0x10c,
            0x100,0x10c,0x100,0x100,0x100,0x100,0x104,0x100].into_iter().enumerate(){
            bus.write(0x4000+index as u32*4,value).map_err(Error::Io)?;
        }
        for (index,value) in [0x00b000b0,0x00900090,0x00d000d0,0x00100010,
            0x00500050,0x00b000b0,0x00b000b0,0x005000b0].into_iter().enumerate(){
            bus.write(0xb020+index as u32*4,value).map_err(Error::Io)?;
        }
        bus.publish();Ok(())
    })
}

/// IP 12.74 RCS startup after GuC registration, with forcewake held. The
/// caller retains a mapped, zeroed 4-KiB HWSP and has not enabled scheduling.
pub fn start_rcs<B:Bus>(bus:&mut B,hwsp:u64)->Result<(),Error<B::Fault>>{
    start_engine(bus, 0x2000, hwsp)?;
    bus.write(0x14800,0x00010001).map_err(Error::Io)?; // shared RCS/CCS domain
    Ok(())
}

/// Xe-LPG+ (IP 12.74) GT0 + RCS0 engine & context workarounds matching Linux
/// `xelpg_gt_workarounds_init`, `engine_fake_wa_init`,
/// `general_render_compute_wa_init`, and `xelpg_ctx_workarounds_init`.
/// Caller holds forcewake.
#[cfg(test)]
pub fn apply_rcs_workarounds<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>>{
    apply_rcs_workarounds_for(bus, 0x7d51)
}

pub fn apply_rcs_workarounds_for<B:Bus>(bus:&mut B, pci_id: u16)->Result<(),Error<B::Fault>>{
    if pci_id == 0xb080 {
        // Xe3 (IP 30.00, Panther Lake) RCS0 non-MCR engine settings, user-space
        // register whitelist (FF_MODE=0x6210, VFL_SCRATCH_PAD=0x62a8, ...), and
        // masked MCR chicken workarounds matching live `gt0/register-save-restore`.
        for (reg, val) in [
            (0x209c, 0x1000_0000), // RING_MI_MODE: clear nested BB enable
            (0x2050, 0x1000_1000),
            (0x20c4, 0x3fff_0306), // RING_CMD_CCTL: default CS MOCS = UC index 3
            (0x20d4, 0x0080_0080),
            (0x229c, 0x0008_0008),
            (0x24d0, 0x0000_6210),
            (0x24d4, 0x0000_62a8),
            (0x24d8, 0x5000_dafc),
            (0x24dc, 0x5000_db01),
            (0x24e0, 0x4000_db1c),
        ] {
            bus.write(reg, val).map_err(Error::Io)?;
        }
        return with_multicast(bus, |bus| {
            // Masked MCR writes broadcast to all instances without unicast reads.
            for (reg, val) in [
                (0x6208, 0x0020_0020), // CHICKEN_RASTER_2
                (0x7300, 0x1020_1020), // COMMON_SLICE_CHICKEN4
                (0x731c, 0x2000_2000), // SLICE_COMMON_ECO_CHICKEN1
                (0xe194, 0x0040_0040), // HALF_SLICE_CHICKEN7
                (0xe4c4, 0x0040_0040),
                (0xe5f4, 0x1000_1000),
            ] {
                bus.write(reg, val).map_err(Error::Io)?;
            }
            bus.publish();
            Ok(())
        });
    }
    bus.write(0x209c, 0x1000_0000).map_err(Error::Io)?;
    // RING_CMD_CCTL(0x2000): default CS read/write MOCS = UC index 9.
    bus.write(0x20c4, 0x3fff_0912).map_err(Error::Io)?;
    let r = bus.read(0x26c0).map_err(Error::Io)?;
    bus.write(0x26c0, r | 0x3ff).map_err(Error::Io)?;
    with_multicast(bus, |bus| {
        // Masked multicast-only writes (no read needed):
        // 0x7004 CACHE_MODE_1 (Wa_18019271663), 0x7044 XEHP_PSS_CHICKEN (Wa_14019877138),
        // 0x6208 CHICKEN_RASTER_2 (TBIMR_FAST_CLIP),
        // 0xe18c GEN10_SAMPLER_MODE (GEN11_INDIRECT_STATE_BASE_ADDR_OVERRIDE | ENABLE_SMALLPL),
        // 0xe49c GEN9_ROW_CHICKEN3 (Wa_14017856879: MTL_DISABLE_FIX_FOR_EOT_FLUSH),
        // 0xe4f4 GEN8_ROW_CHICKEN2 (Wa_14020495402: XELPG_DISABLE_TDL_SVHS_GATING).
        for (reg, val) in [
            (0x7004, 0x0800_0800),
            (0x7044, 0x0020_0020),
            (0x6208, 0x0020_0020),
            (0x7304, 0x2000_2000),
            (0xe18c, 0x0021_0021),
            (0xe49c, 0x0200_0200),
            (0xe4f4, 0x0002_0002),
        ] {
            bus.write(reg, val).map_err(Error::Io)?;
        }
        // MCR read-modify-write requires unicast steering (0, 0) for the read
        // before switching back to multicast broadcast (bit 31) for the write.
        // Covers XEHP_FF_MODE2 (0x6604), Wa_22016670082 (0x8718),
        // XEHP_SQCM EN_32B_ACCESS (0x8724), XEHP_L3SQCREG5 (0xb158, ARL-H 0x1ff),
        // XEHP_L3SCQREG7 BLEND_FILL_CACHING_OPT_DIS (0xb188), and
        // RT_CTRL STACKID_CTRL_512 (0xe530).
        // Do NOT set FORCE_MISS_FTLB (bit 3) on RENDER_MOD_CTRL (0xcf2c) or
        // COMP_MOD_CTRL (0xcf30): Wa_18018781329 applies only to early MTL
        // steppings, not ARL-H IP 12.74 rev 4, and disabling FTLB cripples 3D.
        for (reg, clear, set) in [
            (0x6604, 0x00ff_0000, 0x0004_0000),
            (0x8718, 0u32, 1 << 23),
            (0x8724, 0u32, 1 << 30),
            (0xb158, 0x3ff, 0x1ff),
            (0xb188, 0u32, 1 << 3),
            (0xe530, 0x60, 0x40),
        ] {
            bus.write(0xfd4, 0).map_err(Error::Io)?;
            let val = bus.read(reg).map_err(Error::Io)?;
            bus.write(0xfd4, 1 << 31).map_err(Error::Io)?;
            bus.write(reg, (val & !clear) | set).map_err(Error::Io)?;
        }
        bus.publish();
        Ok(())
    })
}

/// Read MCR registers using unicast steering (group 0, instance 0) under the
/// GT multicast semaphore. Caller holds forcewake.
pub fn read_mcr_unicast<B:Bus, const N: usize>(bus: &mut B, regs: [u32; N]) -> Result<[u32; N], Error<B::Fault>> {
    let mut out = [0u32; N];
    with_multicast(bus, |bus| {
        bus.write(0xfd4, 0).map_err(Error::Io)?;
        for (slot, reg) in out.iter_mut().zip(regs) {
            *slot = bus.read(reg).map_err(Error::Io)?;
        }
        bus.write(0xfd4, 1 << 31).map_err(Error::Io)?;
        Ok(())
    })?;
    Ok(out)
}

/// Caller holds GT1 forcewake. VDBOX0 has its own wake domain for engine MMIO.
#[cfg(test)]
pub fn start_vcs0<B:Bus>(bus: &mut B, hwsp: u64) -> Result<(), Error<B::Fault>> {
    start_vcs0_for(bus, hwsp, 0x7d51)
}

pub fn start_vcs0_for<B:Bus>(bus: &mut B, hwsp: u64, pci_id: u16) -> Result<(), Error<B::Fault>> {
    bus.write(0xc71c, 0x800000ff).map_err(Error::Io)?;
    with_vcs_wake(bus, |bus| {
        if pci_id != 0xb080 {
            // Xe-LPM+ VDBOX0 workarounds from i915 xelpmp_gt_workarounds_init.
            for (register, bits) in [
                (0x1c3f1c, 1 << 3), // Wa_16021867713: keep MFX pipeline clocked
                (0xcf34, 1 << 3),   // Wa_14018575942: bypass VDBOX first-level TLB
                (0x8718, 1 << 23),  // Wa_22016670082: strict read-after-read ordering
            ] {
                let current = bus.read(register).map_err(Error::Io)?;
                bus.write(register, current | bits).map_err(Error::Io)?;
            }
        }
        start_engine(bus, 0x1c0000, hwsp)
    })
}

pub fn with_vcs_wake<B:Bus,T>(bus: &mut B, operation: impl FnOnce(&mut B)->Result<T,Error<B::Fault>>) -> Result<T,Error<B::Fault>> {
    with_wake_domain(bus, 0xa540, 0xd50, operation)
}

pub fn vcs_progress<B:Bus>(bus: &mut B) -> Result<[u32; 6], Error<B::Fault>> {
    with_vcs_wake(bus, |bus| {
        // Ring tail/head/start, active instruction address (low/high), and IPEHR.
        let mut words = [0; 6];
        for (word, offset) in words.iter_mut().zip([0x30, 0x34, 0x38, 0x74, 0x5c, 0x68]) {
            *word = bus.read(0x1c0000 + offset).map_err(Error::Io)?;
        }
        Ok(words)
    })
}

fn start_engine<B:Bus>(bus: &mut B, base: u32, hwsp: u64) -> Result<(), Error<B::Fault>> {
    if hwsp==0 || hwsp&4095!=0 || hwsp>=1u64<<32{return Err(Error::Address);}
    bus.write(base+0x98,u32::MAX).map_err(Error::Io)?; // HWSTAM
    bus.write(base+0x80,hwsp as u32).map_err(Error::Io)?;
    bus.write(base+0x29c,0x00080008).map_err(Error::Io)?; // disable legacy mode
    bus.write(base+0x9c,0x01000000).map_err(Error::Io)?; // masked STOP_RING clear
    bus.read(base+0x9c).map_err(Error::Io)?; // posting read
    Ok(())
}

fn with_multicast<B:Bus>(bus:&mut B,operation:impl FnOnce(&mut B)->Result<(),Error<B::Fault>>)
    ->Result<(),Error<B::Fault>>{
    let start=bus.now_ns();let mut previous=start;let mut acquired=false;
    for _ in 0..100_000 {
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        if bus.read(0xfd0).map_err(Error::Io)?==1 {acquired=true;break;}
        if now-start>=100_000_000 {break;}
        bus.relax();
    }
    if !acquired{return Err(Error::SemaphoreTimeout);}
    let result=(||{
        bus.write(0xfd4,1<<31).map_err(Error::Io)?;
        operation(bus)
    })();
    let release=bus.write(0xfd0,1).map_err(Error::Io);
    result?;release
}

/// Low GuC registers use a separate GSI window on the MTL media GT.
#[derive(Clone, Copy)]
pub enum Tile { Render, Media }
impl Tile {
    pub fn register(self, offset: u32) -> u32 {
        match self { Self::Media if offset < 0x40000 => 0x380000 + offset, _ => offset }
    }
}

#[cfg(not(test))]
pub fn inspect_owned(tile:Tile,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)
    ->Result<Snapshot,Error<aluminos_acpi::host::HostError>> {
    use aluminos_acpi::host::Host;
    struct Registers<'a>{bar:crate::pci_device::Bar<'a>,host:&'a crate::acpi_host::BootstrapHost}
    impl Bus for Registers<'_>{
        type Fault=aluminos_acpi::host::HostError;
        fn read(&mut self,r:u32)->Result<u32,Self::Fault>{self.bar.read32(r as usize)}
        fn write(&mut self,r:u32,v:u32)->Result<(),Self::Fault>{self.bar.write32(r as usize,v)}
        fn publish(&mut self){crate::arch::dma::publish();}
        fn now_ns(&mut self)->u64{self.host.now_ns()}
        fn relax(&mut self){core::hint::spin_loop();}
    }
    let bar=device.bar_window(0,u64::from(tile.register(0)),65536).map_err(Error::Io)?;
    device.enable_memory().map_err(Error::Io)?;
    inspect(&mut Registers{bar,host})
}
