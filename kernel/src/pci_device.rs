//! Exclusive native PCI ownership. Numeric BAR descriptions are never authority.
//! Claims and mapping backing are permanently retained by BootstrapHost (ADR0030).
use crate::derpl_bridge::pci_bus;
use aluminos_acpi::{
    host::{HostError, Result},
    pci::{ResourceKind, Window},
};
pub(crate) use pci_bus::PciSizedBar as SizedBar;

/// Last claim operation attempted; diagnostics confer no device authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStage {
    ConfigConflict { start:u64, owner_start:u64, owner_end:u64, device:bool },
    TranslationEnabled { offset: usize, capability: u16, control: u32 },
    ResetReadback { id:u32, command:u32 }, ResetTranslation, RestoreBars, Inventory, Header, RootConfig, ParentBridge, ConfigExclusivity, ConfigMap, Identity, FunctionReset,
    UsbWindow, UsbReset, NvmeWindow, NvmeReset, DmaOff, BusMasterEnabled, QuarantineWindows, InputReset, BlockReset, SoundReset, LpssReset, NetworkReset, GpuReset, BusMasterClear, BarSizing, BarTranslation,
    BarExclusions, BarMap, DmaAdmission, DmaRead, DmaWrite, DmaReset, DmaVerify, FirmwarePrepare, FirmwareUpload, FirmwareVerify, VbiosRead, VbiosParse, FwsecPrepare, FwsecUpload, FwsecRestore, GspPrepare, GspBoot, FwsecUnload, FwsecReset,
}

/// Access to the mapped ECAM or controller registers for one transaction.
pub(crate) trait Configuration {
    fn owner(&self) -> Option<u32> {
        None
    }
    fn read(&mut self, offset: usize, short: bool) -> Result<u32>;
    fn read8(&mut self, _offset: usize) -> Result<u8> {
        Err(HostError::Unsupported)
    }
    fn write8(&mut self, _offset: usize, _value: u8) -> Result<()> {
        Err(HostError::Unsupported)
    }
    fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()>;
}

// Numeric codes follow aluminos_acpi::host::HostError::status.
fn error_code(error: HostError) -> u32 {
    match error {
        HostError::Mapping => 1,
        HostError::NoMemory => 2,
        HostError::NotFound => 6,
        HostError::Invalid => 7,
        HostError::Unsupported => 8,
        HostError::Internal => 10,
        HostError::Unavailable => 14,
        HostError::Timeout => 18,
        HostError::Denied => 20,
    }
}

fn status(code: u32) -> Result<()> {
    Err(match code {
        0 => return Ok(()),
        1 => HostError::Mapping,
        2 => HostError::NoMemory,
        6 => HostError::NotFound,
        7 => HostError::Invalid,
        8 => HostError::Unsupported,
        14 => HostError::Unavailable,
        18 => HostError::Timeout,
        20 => HostError::Denied,
        _ => HostError::Internal,
    })
}

fn reply(r: pci_bus::PciReply) -> Result<u64> {
    status(r.status)?;
    Ok(r.value)
}

fn timed_io(
    c: &mut impl Configuration,
    mut now: impl FnMut() -> Result<u64>,
) -> impl FnMut(u32, u32, u32) -> pci_bus::PciReply {
    move |offset, width, value| {
        let offset = offset as usize;
        let result = match width {
            0 => now(),
            1 => c.read8(offset).map(u64::from),
            2 | 4 => c.read(offset, width == 2).map(u64::from),
            9 => c.write8(offset, value as u8).map(|()| 0),
            10 | 12 => c.write(offset, width == 10, value).map(|()| 0),
            _ => Err(HostError::Invalid),
        };
        match result {
            Ok(value) => pci_bus::PciReply { value, status: 0 },
            Err(e) => pci_bus::PciReply {
                value: 0,
                status: error_code(e),
            },
        }
    }
}

fn io(c: &mut impl Configuration) -> impl FnMut(u32, u32, u32) -> pci_bus::PciReply {
    timed_io(c, || Err(HostError::Internal))
}

pub(crate) fn claim_config(
    address: aluminos_pci::Address,
    ecam: u64,
    excluded: &[pci_bus::PciSpan],
    stage: &mut ClaimStage,
) -> Result<u32> {
    let bdf = reply(pci_bus::address(
        address.segment,
        address.bus,
        address.device(),
        address.function(),
    ))?;
    let claim = pci_bus::claim(bdf as u32, ecam, excluded);
    if claim.owner_start < claim.owner_end {
        *stage = ClaimStage::ConfigConflict {
            start: claim.start,
            owner_start: claim.owner_start,
            owner_end: claim.owner_end,
            device: claim.device,
        };
    }
    status(claim.status)?;
    Ok(claim.owner)
}

pub(crate) fn reserve_bar(
    owner: u32,
    index: usize,
    start: u64,
    bytes: u64,
    prefetch: bool,
    excluded: &[pci_bus::PciSpan],
) -> Result<()> {
    let index = u32::try_from(index).map_err(|_| HostError::Invalid)?;
    status(pci_bus::reserve_bar(owner, index, start, bytes, prefetch, excluded).status)
}

pub(crate) fn quarantine_decode(c: &mut impl Configuration, command: u32, poisoned: &mut bool) {
    let owner = c.owner().unwrap_or(0);
    let code = pci_bus::quarantine_decode(owner, &mut io(c), command);
    *poisoned |= code != 0 || pci_bus::poisoned();
}

#[derive(Debug)]
pub(crate) struct MsixLayout {
    raw: pci_bus::PciMsixLayout,
    pub(crate) table_bar: u8,
    pub(crate) table_offset: u64,
    pub(crate) entries: u16,
}

pub(crate) fn prepare_msix(
    c: &mut impl Configuration,
    bars: [Option<u64>; 6],
) -> Result<MsixLayout> {
    let lengths = pci_bus::PciBarLengths {
        bytes: bars.map(Option::unwrap_or_default),
    };
    let raw = pci_bus::prepare_msix(&mut io(c), lengths);
    status(raw.status)?;
    Ok(MsixLayout {
        table_bar: raw.table_bar as u8,
        table_offset: raw.table_offset,
        entries: raw.entries as u16,
        raw,
    })
}

pub(crate) fn activate_msix(c: &mut impl Configuration, layout: &MsixLayout) -> Result<()> {
    status(pci_bus::activate_msix(&mut io(c), layout.raw))
}

#[derive(Debug)]
pub(crate) struct MsiLayout(pci_bus::PciMsiLayout);

pub(crate) fn prepare_msi(c: &mut impl Configuration) -> Result<MsiLayout> {
    let raw = pci_bus::prepare_msi(&mut io(c));
    status(raw.status)?;
    Ok(MsiLayout(raw))
}

pub(crate) fn activate_msi(
    c: &mut impl Configuration,
    layout: &MsiLayout,
    address: u64,
    data: u32,
) -> Result<()> {
    status(pci_bus::activate_msi(&mut io(c), layout.0, address, data))
}

pub(crate) fn disable_msi(c: &mut impl Configuration, layout: &MsiLayout) -> Result<()> {
    status(pci_bus::disable_msi(&mut io(c), layout.0))
}

#[cfg(not(test))]
pub(crate) struct MsiRoute {
    pub(crate) source: usize,
    pub(crate) layout: MsiLayout,
    pub(crate) binding: aluminos_platform::Binding,
}

pub(crate) fn clear_reset_interrupts(c: &mut impl Configuration) -> Result<()> {
    status(pci_bus::clear_reset_interrupts(&mut io(c), true).status)
}

pub(crate) fn clear_bus_master(c: &mut impl Configuration) -> Result<()> {
    status(pci_bus::clear_bus_master(&mut io(c)))
}

pub(crate) fn admit_bus_master(c: &mut impl Configuration) -> Result<()> {
    status(pci_bus::admit_bus_master(&mut io(c)))
}

fn sized_bars(bars: pci_bus::PciBars) -> Result<[Option<SizedBar>; 6]> {
    status(bars.status)?;
    Ok(bars.slots.map(|bar| (bar.bytes != 0).then_some(bar)))
}

pub(crate) fn size_bars(c: &mut impl Configuration) -> Result<[Option<SizedBar>; 6]> {
    sized_bars(pci_bus::size_bars(&mut io(c)))
}

pub(crate) fn size_memory_bars(c: &mut impl Configuration) -> Result<[Option<SizedBar>; 6]> {
    sized_bars(pci_bus::size_memory_bars(&mut io(c)))
}

pub(crate) fn restore_reset_bars(c: &mut impl Configuration, bars: &[u32; 6]) -> Result<()> {
    let spec = pci_bus::PciBarSpec {
        saved: *bars,
        masks: [0; 6],
    };
    status(pci_bus::restore_reset_bars(&mut io(c), spec))
}

pub(crate) fn assign_unassigned_bar0(
    c: &mut impl Configuration,
    bus: u64,
    expected_bytes: u64,
) -> Result<()> {
    status(pci_bus::assign_unassigned_bar0(
        &mut io(c),
        bus,
        expected_bytes,
    ))
}

pub(crate) fn bridge_covers(
    c: &mut impl Configuration,
    bar: SizedBar,
    prefetch: bool,
) -> Result<()> {
    status(pci_bus::bridge_covers(&mut io(c), bar, prefetch))
}

fn window(w: Window) -> pci_bus::PciWindow {
    pci_bus::PciWindow {
        bus_start: w.bus_start,
        length: w.length,
        translation: w.translation,
        kind: u32::from(w.kind != ResourceKind::Memory),
    }
}

pub(crate) fn translate(bar: SizedBar, windows: impl Iterator<Item = Window>) -> Result<u64> {
    let windows: alloc::vec::Vec<_> = windows.map(window).collect();
    reply(pci_bus::translate(bar, &windows))
}

pub(crate) fn select_unassigned_mmio_bar(
    windows: &[Window],
    occupied_bases: &[u64],
    bytes: u64,
    conflicts: impl FnMut(u64, u64) -> bool,
) -> Option<u64> {
    let windows: alloc::vec::Vec<_> = windows.iter().copied().map(window).collect();
    pci_bus::select_unassigned_mmio_bar(&windows, occupied_bases, bytes, conflicts)
}

pub(crate) fn bounds(length: u64, offset: usize, bytes: usize) -> Result<()> {
    pci_bus::bounds(length, offset as u64, bytes as u64)
        .then_some(())
        .ok_or(HostError::Invalid)
}

#[allow(dead_code)]
pub(crate) fn find_pcie_ext_cap(c: &mut impl Configuration, cap_id: u16) -> Result<Option<usize>> {
    let offset = pci_bus::find_pcie_ext_cap(&mut io(c), cap_id);
    Ok((offset != 0).then_some(offset as usize))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ActiveTranslation {
    pub offset: usize,
    pub capability: u16,
    pub control: u32,
}

pub(crate) fn active_translation(c: &mut impl Configuration) -> Result<Option<ActiveTranslation>> {
    let active = pci_bus::active_translation(&mut io(c));
    status(active.status)?;
    Ok((active.offset != 0).then_some(ActiveTranslation {
        offset: active.offset as usize,
        capability: active.capability as u16,
        control: active.control,
    }))
}

pub(crate) fn translation_off(c: &mut impl Configuration) -> Result<()> {
    status(pci_bus::translation_off(&mut io(c)))
}

pub(crate) fn idle_pcie_function(c: &mut impl Configuration) -> Result<()> {
    status(pci_bus::idle_pcie_function(&mut io(c)))
}

pub(crate) fn suspend_pm_d3hot(c: &mut impl Configuration) -> Result<bool> {
    reply(pci_bus::suspend_pm_d3hot(&mut io(c))).map(|value| value != 0)
}

pub(crate) fn wake_pm_d0(
    c: &mut impl Configuration,
    now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::wake_pm_d0(&mut timed_io(c, now)))
}

pub(crate) fn function_reset(
    c: &mut impl Configuration,
    now_ns: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::function_reset(&mut timed_io(c, now_ns)))
}

pub(crate) fn reset_xhci(
    mmio: &mut impl Configuration,
    vendor: u16,
    now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::reset_xhci(&mut timed_io(mmio, now), vendor))
}

pub(crate) fn reset_nvme(
    mmio: &mut impl Configuration,
    now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::reset_nvme(&mut timed_io(mmio, now)))
}

pub(crate) fn reset_hda(
    mmio: &mut impl Configuration,
    now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::reset_hda(&mut timed_io(mmio, now)))
}

pub(crate) fn reset_lpss_i2c(
    mmio: &mut impl Configuration,
    now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    status(pci_bus::reset_lpss_i2c(&mut timed_io(mmio, now)))
}

#[cfg(not(test))]
pub use native::{Bar, Device, claim_diagnosed};
#[cfg(not(test))]
pub(crate) use native::{ProtocolReset, WcBar, RetainedBar};
#[cfg(not(test))]
pub(crate) use native::{claim_handoff,claim_xhci,claim_nvme,claim_hda,claim_lpss_i2c};
#[cfg(not(test))]
pub(crate) use native::claim_intel_gpu;
#[cfg(not(test))]
pub(crate) use native::{claim_nvidia, claim_nvidia_audio};
#[cfg(not(test))]
mod native {
    use super::*;
    use crate::{acpi_host::{BootstrapHost, FunctionToken}, pci_guest::Inventory};
    use aluminos_acpi::{host::MemoryWidth, pci::PciRoot};
    use core::marker::PhantomData;
    /// Reset before sizing resources: BAR0 protocol reset or PCIe FLR.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ProtocolReset { Xhci, Nvme, Hda, LpssI2c, PcieFlr }

    /// Affine bootstrap-thread capability; dropping it never returns the function
    /// to firmware. No public constructor, numeric token, pointer or Clone.
    pub struct Device<'h> {
        host: &'h BootstrapHost,
        id: FunctionToken,
        root: PciRoot,
        address: aluminos_pci::Address,
        pub(crate) parent_address: Option<aluminos_pci::Address>,
        _cpu: PhantomData<*mut ()>,
    }

    pub fn claim_nvidia<'h>(host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>,
        proof: &crate::boot_launch::VerifiedNvidiaHandoff, stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(host) { return Err(HostError::Denied); }
        let n = crate::nvidia_probe::discover(inventory.functions()).map_err(|_|HostError::Denied)?;
        let parent = inventory.functions().iter().find(|f| f.address.bus == 0 && f.address.device() == 2
            && f.address.function() == 0 && f.address.segment == 0).ok_or(HostError::Denied)?;
        let id = host.claim_nvidia_function(root, &n.gpu, parent, proof, stage)?;
        Ok(Device { host, id, root: *root, address: n.gpu.address, parent_address: Some(parent.address), _cpu: PhantomData })
    }

    pub fn claim_nvidia_audio<'h>(gpu: &Device<'h>, inventory: &Inventory<'h>,
        stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(gpu.host) { return Err(HostError::Denied); }
        let n = crate::nvidia_probe::discover(inventory.functions()).map_err(|_|HostError::Denied)?;
        if gpu.address != n.gpu.address { return Err(HostError::Denied); }
        let parent = inventory.functions().iter().find(|f| f.address.bus == 0 && f.address.device() == 2
            && f.address.function() == 0 && f.address.segment == 0).ok_or(HostError::Denied)?;
        let id = gpu.host.claim_nvidia_audio(&gpu.root, &n.audio, parent, &gpu.id, stage)?;
        Ok(Device { host: gpu.host, id, root: gpu.root, address: n.audio.address, parent_address: Some(parent.address), _cpu: PhantomData })
    }
    pub(crate) fn claim_xhci<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,proof:&crate::boot_launch::VerifiedUsbHandoff,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_xhci_function(root,function,proof,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_hda<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_hda_function(root,function,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_lpss_i2c<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_lpss_i2c_function(root,function,inventory.functions(),stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_nvme<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,parent:Option<&aluminos_pci::Function>,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_nvme_function(root,function,parent,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:parent.map(|p| p.address),_cpu:PhantomData})
    }
    pub(crate) fn claim_intel_gpu<'h>(host: &'h BootstrapHost, root: &PciRoot,
        inventory: &Inventory<'h>, proof: &crate::boot_launch::VerifiedIntelGpu,
        stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(host) { return Err(HostError::Denied); }
        let function=crate::intel_gpu::discover(inventory.functions()).ok_or(HostError::Denied)?;
        let id=host.claim_intel_gpu_function(root,&function,proof,stage)?;
        Ok(Device {host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    /// Same claim transaction, with its last attempted stage on error.
    pub fn claim_diagnosed<'h>(
        host: &'h BootstrapHost,
        root: &PciRoot,
        inventory: &Inventory<'h>,
        index: usize,
        stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        claim_inner(host, root, inventory, index, None, stage)
    }
    pub(crate) fn claim_handoff<'h>(
        host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>, index: usize,
        proof: crate::input_handoff::FirmwareHandoff<'_>, stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        claim_inner(host, root, inventory, index, Some(proof), stage)
    }
    fn claim_inner<'h>(
        host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>, index: usize,
        proof: Option<crate::input_handoff::FirmwareHandoff<'_>>, stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        *stage = ClaimStage::Inventory;
        if !inventory.belongs_to(host) {
            return Err(HostError::Denied);
        }
        let function = inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id = host.claim_function(root, function, proof, stage)?;
        Ok(Device {
            host,
            id,
            root: *root,
            address: function.address,
            parent_address: None,
            _cpu: PhantomData,
        })
    }
    impl Device<'static> {
        pub(crate) fn runtime_candidate(&self)
            -> Result<alloc::sync::Arc<crate::acpi_host::RuntimeDevice>> {
            self.host.device_runtime(&self.id)
        }
    }
    impl Device<'_> {
        pub(crate) fn suspend_d3hot(&self) -> Result<bool> {
            self.host.device_suspend_d3hot(&self.id)
        }
        pub(crate) fn prepare_msix(&self) -> Result<MsixLayout> { self.host.device_prepare_msix(&self.id) }
        pub(crate) fn activate_msix(&self, layout: &MsixLayout) -> Result<()> { self.host.device_activate_msix(&self.id, layout) }
        pub(crate) fn enable_service_msi(&self, message: aluminos_platform::MsiMessage) -> Result<()> {
            self.host.device_enable_service_msi(&self.id, message)
        }
        pub(crate) fn enable_msi(&self,domain:&crate::dma::Domain<'_, '_>)->Result<MsiRoute> {
            if !domain.belongs_to(self) || !domain.direct_msi || self.address.segment!=0 {
                return Err(HostError::Denied);
            }
            self.host.device_enable_msi(&self.id)
        }
        pub(crate) fn disable_msi(&self,route:MsiRoute)->Result<()> {
            self.host.device_disable_msi(&self.id,&route)
        }
        pub fn root(&self) -> &PciRoot {
            &self.root
        }
        pub fn address(&self) -> aluminos_pci::Address {
            self.address
        }
        pub(crate) fn belongs_to(&self, host: &BootstrapHost) -> bool {
            core::ptr::eq(self.host, host)
        }
        pub(crate) fn enable_bus_master(&self, domain: &crate::dma::Domain<'_, '_>) -> Result<()> {
            if !domain.belongs_to(self) { return Err(HostError::Denied); }
            self.host.device_enable_bus_master(&self.id)
        }

        pub(crate) fn nvidia_reset(&self)->Result<()> {self.host.device_nvidia_reset(&self.id)}
        pub fn dma_preflight(&self) -> Result<()> {
            self.host.device_dma_preflight(&self.id)
        }
        pub fn config_read(&self, offset: usize, width: aluminos_acpi::host::Width) -> Result<u32> {
            self.host.device_config_read(&self.id, offset, width)
        }

        /// Enable memory decode only, after every BAR is validated and reserved.
        /// This cannot enable bus mastering or grant DMA/interrupt authority.
        pub fn enable_memory(&self) -> Result<()> {
            self.host.device_enable_memory(&self.id)
        }
        /// Map and borrow a bounded BAR-relative window. All earlier handles
        /// for this BAR must have been dropped; unrelated BARs remain reserved.
        pub fn bar_window(&self, index:u8, offset:u64, length:u64) -> Result<Bar<'_>> {
            self.host.device_bar_window(&self.id,index,offset,length)?;
            Ok(Bar {host:self.host,id:&self.id,index,offset,length,release:true,_borrow:PhantomData})
        }
        /// Stable WC virtual mapping of an exclusively borrowed prefetchable
        /// PCI memory aperture. This does not create device-side translations.
        pub(crate) fn wc_window(&self,index:u8,offset:u64,length:u64)->Result<WcBar<'_>> {
            let (lease,pointer)=self.host.device_wc_window(&self.id,index,offset,length)?;
            Ok(WcBar {host:self.host,id:&self.id,index,lease,pointer,length})
        }
        pub(crate) fn bar_bytes(&self,index:u8)->Result<u64> {self.host.device_bar_bytes(&self.id,index)}
        pub fn bar(&self, index: u8) -> Result<Bar<'_>> {
            let length = self.host.device_bar_length(&self.id, index)?;
            Ok(Bar {
                host: self.host,
                id: &self.id,
                index,
                offset: 0,
                length,
                release: true,
                _borrow: PhantomData,
            })
        }
    }
    /// Retains a CPU mapping, not GPU allocation ownership. Drivers must keep
    /// GPU translations/backing stable throughout every access, and drain WC
    /// writes before publishing work. No Rust references to device memory.
    pub(crate) struct WcBar<'d> {
        host:&'d BootstrapHost,
        id:&'d FunctionToken,
        index:u8,
        lease:core::num::NonZeroUsize,
        pointer:usize,
        length:u64,
    }
    impl WcBar<'_> {
        pub(crate) fn address(&self,offset:u64,bytes:u64)->Result<usize> {
            let address = reply(pci_bus::subregion(self.pointer as u64, self.length, offset, bytes))?;
            usize::try_from(address).map_err(|_| HostError::Invalid)
        }
    }
    impl Drop for WcBar<'_> {
        fn drop(&mut self) {self.host.device_release_wc(self.id,self.index,self.lease);}
    }
    /// Bounded MMIO: Host admits one live top-level handle per disjoint BAR.
    /// Shared Device borrow permits a DMA Domain to retain authentic identity;
    /// each subregion exclusively borrows its parent MMIO handle.
    /// No raw-address escape. Register semantics remain the driver's obligation.
    pub struct Bar<'d> {
        host: &'d BootstrapHost,
        id: &'d FunctionToken,
        index: u8,
        offset: u64,
        length: u64,
        release: bool,
        _borrow: PhantomData<&'d mut Device<'d>>,
    }
    impl Drop for Bar<'_> {
        fn drop(&mut self) {
            if self.release {
                self.host.device_release_bar(self.id, self.index);
            }
        }
    }
    /// MMIO for a controller whose exclusive driver moves between CPUs.
    /// Keeping the original borrow pins the mapping until bootstrap teardown.
    pub(crate) struct RetainedBar<'d> { lease: Bar<'d>, base: usize }
    impl<'d> Bar<'d> {
        /// # Safety
        /// The controller owner must exclude reset, decode changes and BAR
        /// remapping through the last access, and drop this borrow on CPU0.
        pub(crate) unsafe fn into_retained(self) -> Result<RetainedBar<'d>> {
            let base=self.host.retained_bar_base(self.id,self.index,self.offset,self.length)?;
            Ok(RetainedBar {lease:self,base})
        }
    }
    impl RetainedBar<'_> {
        pub(crate) fn access(&mut self, offset:usize, w:MemoryWidth, value:Option<u64>)->Result<u64> {
            let bytes=match w {MemoryWidth::U8=>1,MemoryWidth::U16=>2,MemoryWidth::U32=>4,MemoryWidth::U64=>8};
            let address = reply(pci_bus::retained_address(
                self.base as u64, self.lease.length, offset as u64, bytes,
            ))?;
            let pointer = address as *mut u8;
            // SAFETY: the retained exclusive mapping contains the aligned access.
            unsafe {match value {
                Some(v)=>{crate::acpi_host::write_mmio(pointer,w,v);Ok(0)}
                None=>Ok(crate::acpi_host::read_mmio(pointer,w)),
            }}
        }
    }
    impl Bar<'_> {
        pub fn len(&self) -> u64 {
            self.length
        }
        pub fn subregion(&mut self, offset: u64, length: u64) -> Result<Bar<'_>> {
            let offset = reply(pci_bus::subregion(self.offset, self.length, offset, length))?;
            Ok(Bar {
                host: self.host,
                id: self.id,
                index: self.index,
                offset,
                length,
                release: false,
                _borrow: PhantomData,
            })
        }
        fn access(&mut self, offset: usize, width: MemoryWidth, write: Option<u64>) -> Result<u64> {
            let bytes = match width {
                MemoryWidth::U8 => 1,
                MemoryWidth::U16 => 2,
                MemoryWidth::U32 => 4,
                MemoryWidth::U64 => 8,
            };
            bounds(self.length, offset, bytes)?;
            let offset = self
                .offset
                .checked_add(offset as u64)
                .ok_or(HostError::Invalid)?;
            self.host
                .device_access(self.id, self.index, offset, width, write)
        }
        pub fn read8(&mut self, o: usize) -> Result<u8> {
            self.access(o, MemoryWidth::U8, None).map(|v| v as u8)
        }
        pub fn read16(&mut self, o: usize) -> Result<u16> {
            self.access(o, MemoryWidth::U16, None).map(|v| v as u16)
        }
        pub fn read32(&mut self, o: usize) -> Result<u32> {
            self.access(o, MemoryWidth::U32, None).map(|v| v as u32)
        }
        pub fn read64(&mut self, o: usize) -> Result<u64> {
            self.access(o, MemoryWidth::U64, None)
        }
        pub fn write8(&mut self, o: usize, v: u8) -> Result<()> {
            self.access(o, MemoryWidth::U8, Some(v as u64)).map(|_| ())
        }
        pub fn write16(&mut self, o: usize, v: u16) -> Result<()> {
            self.access(o, MemoryWidth::U16, Some(v as u64)).map(|_| ())
        }
        pub fn write32(&mut self, o: usize, v: u32) -> Result<()> {
            self.access(o, MemoryWidth::U32, Some(v as u64)).map(|_| ())
        }
        pub fn write64(&mut self, o: usize, v: u64) -> Result<()> {
            self.access(o, MemoryWidth::U64, Some(v)).map(|_| ())
        }
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;

    #[test]
    fn bus_master_requires_real_command_readback_with_other_bits_set() {
        struct Command {
            initial: u32,
            observed: u32,
            request: Option<u32>,
        }
        impl Configuration for Command {
            fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
                match (offset, short) {
                    (4, true) if self.request.is_none() => Ok(self.initial),
                    (4, true) => Ok(self.observed),
                    (6, true) => Ok(0),
                    _ => Err(HostError::Invalid),
                }
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
                if (offset, short) != (4, true) || self.request.is_some() {
                    return Err(HostError::Invalid);
                }
                self.request = Some(value);
                Ok(())
            }
        }
        let command = 0x142;
        for (observed, expected) in [
            (command | 0x404, Ok(())),
            (command | 0x400, Err(HostError::Mapping)),
            (0x406, Err(HostError::Mapping)),
        ] {
            let mut c = Command { initial: command, observed, request: None };
            assert_eq!(admit_bus_master(&mut c), expected);
            assert_eq!(c.request, Some(0x546));
        }
    }

    #[test]
    fn configuration_errors_survive_the_bus_callback() {
        struct Fault(HostError);
        impl Configuration for Fault {
            fn read(&mut self, _: usize, _: bool) -> Result<u32> { Err(self.0) }
            fn write(&mut self, _: usize, _: bool, _: u32) -> Result<()> { Ok(()) }
        }
        for e in [
            HostError::Unavailable, HostError::Unsupported, HostError::NoMemory,
            HostError::Mapping, HostError::NotFound, HostError::Invalid,
            HostError::Timeout, HostError::Denied, HostError::Internal,
        ] {
            let mut c = Fault(e);
            assert_eq!(active_translation(&mut c), Err(e));
            assert_eq!(find_pcie_ext_cap(&mut c, 0x1e), Ok(None));
        }
    }
}

#[cfg(test)]
mod lpss_bar_tests {
    use super::*;

    struct FakeConfig {
        command: u16,
        bar0: u32,
        bar1: u32,
        mask0: u32,
        mask1: u32,
    }
    impl Configuration for FakeConfig {
        fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
            match (offset, short) {
                (4, true) => Ok(u32::from(self.command)),
                (16, false) => Ok(self.bar0),
                (20, false) => Ok(self.bar1),
                _ => Err(HostError::Invalid),
            }
        }
        fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
            match (offset, short) {
                (16, false) => {
                    self.bar0 = if value == u32::MAX { self.mask0 } else { (value & self.mask0) | 4 };
                    Ok(())
                }
                (20, false) => {
                    self.bar1 = if value == u32::MAX { self.mask1 } else { value & self.mask1 };
                    Ok(())
                }
                _ => Err(HostError::Invalid),
            }
        }
    }

    #[test]
    fn select_unassigned_mmio_bar_avoids_firmware_bars_and_conflicts() {
        let windows = [
            Window { kind: ResourceKind::Memory, bus_start: 0x8080_0000, length: 0x5f80_0000, translation: 0 },
            Window { kind: ResourceKind::Memory, bus_start: 0x80_0000_0000, length: 0x380_0000_0000, translation: 0 },
        ];
        let occupied = [0x80_0000_0000, 0x80_7000_0000, 0x80_7137_7000];
        let first = select_unassigned_mmio_bar(&windows, &occupied, 4096, |_, _| false).unwrap();
        assert!(first >= 0x80_b100_0000 && first < (1u64 << 42));
        assert_eq!(first & 0xfff, 0);
        let second = select_unassigned_mmio_bar(&windows, &occupied, 4096, |addr, _| addr == first).unwrap();
        assert_eq!(second, first + 4096);
    }

    #[test]
    fn assign_unassigned_bar0_programs_64bit_4k_bar_only_when_idle() {
        let mut cfg = FakeConfig { command: 0, bar0: 4, bar1: 0, mask0: 0xffff_f004, mask1: 0xffff_ffff };
        assign_unassigned_bar0(&mut cfg, 0x80_b200_3000, 4096).unwrap();
        assert_eq!(cfg.bar0, 0xb200_3004);
        assert_eq!(cfg.bar1, 0x80);
        // Reject when decode is enabled or BAR is already assigned.
        cfg.command = 2;
        assert_eq!(assign_unassigned_bar0(&mut cfg, 0x80_b200_4000, 4096), Err(HostError::Denied));
        cfg.command = 0;
        assert_eq!(assign_unassigned_bar0(&mut cfg, 0x80_b200_4000, 4096), Err(HostError::Denied));
    }

    #[test]
    fn suspend_pm_d3hot_disables_decode_and_sets_d3hot_in_pmcsr() {
        struct PmConfig {
            regs: [u8; 256],
        }
        impl Configuration for PmConfig {
            fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
                if short {
                    Ok(u32::from(u16::from_le_bytes([self.regs[offset], self.regs[offset + 1]])))
                } else {
                    Ok(u32::from_le_bytes([
                        self.regs[offset],
                        self.regs[offset + 1],
                        self.regs[offset + 2],
                        self.regs[offset + 3],
                    ]))
                }
            }
            fn read8(&mut self, offset: usize) -> Result<u8> {
                Ok(self.regs[offset])
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
                if short {
                    let bytes = (value as u16).to_le_bytes();
                    self.regs[offset] = bytes[0];
                    self.regs[offset + 1] = bytes[1];
                } else {
                    let bytes = value.to_le_bytes();
                    self.regs[offset..offset + 4].copy_from_slice(&bytes);
                }
                Ok(())
            }
        }
        let mut cfg = PmConfig { regs: [0u8; 256] };
        cfg.write(4, true, 0x0007).unwrap(); // IO + MEM + BME active
        cfg.write(6, true, 0x0010).unwrap(); // Capabilities list present
        cfg.regs[0x34] = 0x50;
        // First cap at 0x50: vendor-specific (0x09) -> next 0x80
        cfg.write(0x50, false, 0x0000_8009).unwrap();
        // Second cap at 0x80: Power Management (0x01) -> next 0x00, PMCSR=0x0008 (NoSoftReset, D0)
        cfg.write(0x80, false, 0x0003_0001).unwrap();
        cfg.write(0x84, true, 0x0008).unwrap();

        assert_eq!(suspend_pm_d3hot(&mut cfg), Ok(true));
        assert_eq!(cfg.read(4, true).unwrap(), 0x0400); // BME/MEM/IO cleared, INTx disabled
        assert_eq!(cfg.read(0x84, true).unwrap(), 0x000b); // NoSoftReset preserved, state = D3hot (3)

        // Device without capabilities list returns Ok(false) untouched.
        let mut no_cap = PmConfig { regs: [0u8; 256] };
        assert_eq!(suspend_pm_d3hot(&mut no_cap), Ok(false));
    }

    #[test]
    fn function_reset_preserves_pcie_l1_pm_substates() {
        struct FlrConfig {
            regs: [u8; 4096],
        }
        impl Configuration for FlrConfig {
            fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
                if short {
                    Ok(u32::from(u16::from_le_bytes([self.regs[offset], self.regs[offset + 1]])))
                } else {
                    Ok(u32::from_le_bytes([
                        self.regs[offset],
                        self.regs[offset + 1],
                        self.regs[offset + 2],
                        self.regs[offset + 3],
                    ]))
                }
            }
            fn read8(&mut self, offset: usize) -> Result<u8> {
                Ok(self.regs[offset])
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
                if short {
                    let bytes = (value as u16).to_le_bytes();
                    self.regs[offset] = bytes[0];
                    self.regs[offset + 1] = bytes[1];
                } else {
                    let bytes = value.to_le_bytes();
                    self.regs[offset..offset + 4].copy_from_slice(&bytes);
                }
                // Emulate hardware FLR clearing DevCtl, LnkCtl, DevCtl2, and L1SubCtl1/2.
                if offset == 0x70 + 8 && (value & 0x8000) != 0 {
                    self.regs[0x78..0x7a].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x80..0x82].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x98..0x9a].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x208..0x20c].copy_from_slice(&0u32.to_le_bytes());
                    self.regs[0x20c..0x210].copy_from_slice(&0u32.to_le_bytes());
                }
                Ok(())
            }
        }
        let mut cfg = FlrConfig { regs: [0u8; 4096] };
        cfg.write(0, false, 0x5428_1344).unwrap(); // Micron NVMe vendor/device
        cfg.write(4, true, 0x0007).unwrap();
        cfg.write(6, true, 0x0010).unwrap();
        cfg.regs[0x34] = 0x70;
        // PCIe capability (0x10) at 0x70, version 2, endpoint type 0
        cfg.write(0x70, false, 0x0002_0010).unwrap();
        cfg.write(0x74, false, 1 << 28).unwrap(); // FLR capable
        cfg.write(0x78, true, 0x0010).unwrap(); // DevCtl
        cfg.write(0x80, true, 0x0142).unwrap(); // LnkCtl: ASPM L1 + ClockPM + CommClk
        cfg.write(0x98, true, 0x0400).unwrap(); // DevCtl2: LTR enable
        // Extended cap 0x100: dummy cap 0x0001 -> next 0x200
        cfg.write(0x100, false, (0x200 << 20) | 0x0001).unwrap();
        // Extended cap 0x200: L1 PM Substates (0x001e) -> next 0
        cfg.write(0x200, false, 0x0001_001e).unwrap();
        cfg.write(0x208, false, 0x0000_000f).unwrap(); // L1SubCtl1: PCI-PM L1.1/1.2 + ASPM L1.1/1.2
        cfg.write(0x20c, false, 0x0000_0028).unwrap(); // L1SubCtl2: T_POWER_ON

        let mut clock = 0u64;
        function_reset(&mut cfg, || {
            clock += 60_000_000;
            Ok(clock)
        })
        .unwrap();

        assert_eq!(cfg.read(0x80, true).unwrap(), 0x0142);
        assert_eq!(cfg.read(0x98, true).unwrap(), 0x0400);
        assert_eq!(cfg.read(0x208, false).unwrap(), 0x0000_000f);
        assert_eq!(cfg.read(0x20c, false).unwrap(), 0x0000_0028);
    }
}
