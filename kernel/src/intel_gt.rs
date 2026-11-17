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

fn wait<B:Bus>(bus:&mut B,set:bool)->Result<(),Error<B::Fault>> {
    let start=bus.now_ns();let mut previous=start;let mut ack=0;
    for _ in 0..100_000 {
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        ack=bus.read(ACK).map_err(Error::Io)?;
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
    bus.write(REQUEST,1<<16).map_err(Error::Io)?;
    wait(bus,false)?;
    let result=(||{
        bus.write(REQUEST,(1<<16)|1).map_err(Error::Io)?;
        wait(bus,true)?;
        operation(bus)
    })();
    // A read failure still releases our wake request. Neither failure nor
    // releasing forcewake permits reclaiming any live GPU DMA allocation.
    let release=bus.write(REQUEST,1<<16).map_err(Error::Io).and_then(|_|wait(bus,false));
    let snapshot=result?;release?;Ok(snapshot)
}

/// Caller holds GT forcewake and exclusive driver ownership. MTL's semaphore
/// arbitrates with firmware agents too; reads acquire, writing one releases.
/// PAT[2] is uncached, PAT[3] is WB with one-way coherency. GGTT has only two
/// PAT bits and cannot select PAT[4] (two-way coherency).
pub fn setup_pat<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>> {
    with_multicast(bus,|bus|{
        for (index,value) in [0,4,12,2,3].into_iter().enumerate() {
            bus.write(0x4800+index as u32*4,value).map_err(Error::Io)?;
        }
        bus.publish();Ok(())
    })
}

/// MTL/ARL global MOCS and paired L3 controls. Matches the IP 12.70..12.74
/// hardware table: unused indices 10..13 use cached entry 1. MOCS index 9 is
/// uncached; it is independent of the PTE's PAT index. Caller holds forcewake.
pub fn setup_mocs<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>>{
    for (index,value) in [0,0x100,0x100,0x10c,0x100,0x10c,0x100,0x10c,
        0x100,0x10c,0x100,0x100,0x100,0x100,0x104,0x100].into_iter().enumerate(){
        bus.write(0x4000+index as u32*4,value).map_err(Error::Io)?;
    }
    with_multicast(bus,|bus|{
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
    if hwsp==0 || hwsp&4095!=0 || hwsp>=1u64<<32{return Err(Error::Address);}
    bus.write(0x2098,u32::MAX).map_err(Error::Io)?; // HWSTAM
    bus.write(0x2080,hwsp as u32).map_err(Error::Io)?;
    bus.write(0x229c,0x00080008).map_err(Error::Io)?; // disable legacy mode
    bus.write(0x209c,0x01000000).map_err(Error::Io)?; // masked STOP_RING clear
    bus.read(0x209c).map_err(Error::Io)?; // posting read
    bus.write(0x14800,0x00010001).map_err(Error::Io)?; // shared RCS/CCS domain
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

#[cfg(not(test))]
pub fn inspect_owned(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)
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
    let bar=device.bar_window(0,0,65536).map_err(Error::Io)?;
    device.enable_memory().map_err(Error::Io)?;
    inspect(&mut Registers{bar,host})
}
