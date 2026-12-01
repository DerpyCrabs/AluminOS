//! First real device claim/reset and admitted owned-buffer lifecycle.
//! No queue addresses are programmed and bus mastering remains disabled.
use aluminos_acpi::{host::{Host, HostError, Width}, pci::{Interpreter,PciRoots}};
use aluminos_pci::{CapabilityKind,VirtioCapability};
use crate::{acpi_host::BootstrapHost,boot_launch::Verified,frame_owner::Frames,pci_guest::Inventory};
#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
#[derive(Debug)]
pub enum Error { Claim { stage: crate::pci_device::ClaimStage, source: HostError }, Capability, Native(HostError), Domain(crate::dma::Error), Frame, Reset, Data }
impl From<HostError> for Error {fn from(e:HostError)->Self {Self::Native(e)}}
impl From<crate::dma::Error> for Error {fn from(e:crate::dma::Error)->Self {Self::Domain(e)}}
pub fn run(host:&BootstrapHost,interpreter:&Interpreter<'_>,roots:&PciRoots,
    inventory:&Inventory<'_>,frames:&Frames,launch:&Verified,handoff:Option<&crate::boot_launch::VerifiedInputHandoff>)->Result<usize,Error> {
    let mut completed=0;
    for (index,function) in inventory.functions().iter().enumerate() {
        if function.vendor_id!=0x1af4 || function.device_id!=0x1052 {continue;}
        let mut common:Option<(u8,VirtioCapability)>=None;
        for cap in function.capabilities() {
            if let CapabilityKind::Virtio(value)=cap.kind {
                if value.cfg_type==1 {
                    if common.replace((cap.offset,value)).is_some() {return Err(Error::Capability);}
                }
            }
        }
        let (cap_offset,common)=common.filter(|(_,c)|c.length>=56).ok_or(Error::Capability)?;
        let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::Capability)?;
        let mut stage=crate::pci_device::ClaimStage::Inventory;
        let device=match handoff {
            Some(proof)=>crate::input_handoff::claim(host,root,inventory,index,proof,&mut stage),
            None=>crate::pci_device::claim_diagnosed(host,root,inventory,index,&mut stage),
        }.map_err(|source|Error::Claim{stage,source})?;
        let c=usize::from(cap_offset);
        if device.config_read(c,Width::U8)?!=9 || device.config_read(c+2,Width::U8)?<16
            || device.config_read(c+3,Width::U8)?!=1 || device.config_read(c+4,Width::U8)?!=u32::from(common.bar)
            || u64::from(device.config_read(c+8,Width::U32)?)!=common.offset
            || u64::from(device.config_read(c+12,Width::U32)?)!=common.length {return Err(Error::Capability);}
        let mut bar=device.bar(common.bar)?;
        let mut registers=bar.subregion(common.offset,common.length)?;
        device.enable_memory()?;
        registers.write8(20,0)?;
        let deadline=host.now_ns().saturating_add(100_000_000);
        let mut reset=false;
        for _ in 0..1_000_000 {
            if registers.read8(20)?==0 {reset=true;break;}
            if host.now_ns()>=deadline {break;}
            host.stall_us(1);
        }
        if !reset {return Err(Error::Reset);}
        let domain=crate::dma::Domain::admit(&device,launch.platform(interpreter)?)?;
        let pages=frames.allocate(1,1).map_err(|_|Error::Frame)?;
        let mut buffer=domain.map_owned(pages,crate::dma::Direction::Bidirectional,u64::MAX)?;
        if buffer.as_bytes().iter().any(|&v|v!=0) {return Err(Error::Data);}
        buffer.as_bytes_mut().fill(0xa7);
        let published=buffer.publish();
        if published.address().get()==0 || published.len()!=4096 {return Err(Error::Data);}
        // SAFETY: this exact exclusively claimed virtio requester completed reset
        // above. Domain admission rechecked disabled bus mastering/translation.
        // No address was ever written to a device register/descriptor, no queue
        // was enabled, and no other owner can configure this function. Therefore
        // hardware cannot access any byte of this newly allocated buffer.
        let reclaimed=unsafe {published.reclaim_quiesced()};
        if reclaimed.as_bytes().iter().any(|&v|v!=0xa7) {return Err(Error::Data);}
        drop(reclaimed);
        completed+=1;
    }
    if completed!=2 {return Err(Error::Capability);}
    Ok(completed)
}
