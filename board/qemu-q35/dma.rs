//! Separate board-local contracts for emulated PCI and pinned VFIO A2000.
//! Specification and launch trust boundary: ADR0031.
#[cfg(not(test))]
pub use native::Platform;

/// Numeric firmware inventory gate only; never creates platform authority.
pub(crate) fn supported_inventory(iort: bool, dmar: bool, viot: bool, ivrs: bool) -> bool {
    !iort && !dmar && !viot && !ivrs
}
#[cfg(not(test))]
mod native {
    use crate::dma::Error;
    use aluminos_acpi::{
        dma::{Coherence, PendingDomain, Topology},
        pci::{DmaTables, Interpreter},
    };

    /// Affine proof, no public fields/Clone/numeric constructor. Retains authentic
    /// interpreter table borrows. Only the trusted launch-module validator may
    /// discharge the unsafe boot contract below; board selection is not evidence.
    pub struct Platform<'a> {
        tables: DmaTables<'a>,
        vfio_a2000: bool,
        vfio_intel: bool,
    }
    impl<'a> Platform<'a> {
        /// # Safety
        /// Caller validated the trusted bootloader-delivered harness module against
        /// this exact board/QEMU executable+version and complete immutable launch
        /// allowlist. It proves QEMU's direct coherent emulated PCI address space:
        /// no guest IOMMU/remapper (even unreported), PCI hotplug, firmware
        /// reconfiguration or external DMA backends for admitted endpoints.
        /// Ordinary profiles also exclude passthrough and bridges entirely.
        /// All endpoints admitted by this authority are reviewed root-attached
        /// virtio devices or the reviewed QEMU xHCI/NVMe controllers. The explicit browser/Mesa-NVIDIA profiles may additionally
        /// contain an isolated VFIO GPU, admitted only by its separate proof. The module is launch provenance,
        /// not a hardware attestation. Missing/mismatched provenance MUST NOT call this function.
        /// Keep the launch/memory path immutable for all domains, including leaks.
        /// Authentic interpreter must belong to that boot, with retained tables.
        pub unsafe fn from_boot_contract(interpreter: &'a Interpreter<'_>) -> Result<Self, Error> {
            // DmaTables is public numeric evidence, so never accept one from caller.
            let tables = interpreter.dma_tables().map_err(|_| Error::Firmware)?;
            // IVRS is not covered by evaluate(); reject even if DMAR/VIOT absent.
            // Unknown/unreported paths are excluded by the exact launch contract,
            // not by assuming this list is a universal remapper inventory.
            let ivrs = interpreter
                .has_table(b"IVRS")
                .map_err(|_| Error::Firmware)?;
            if !super::supported_inventory(
                tables.iort.is_some(),
                tables.dmar.is_some(),
                tables.viot.is_some(),
                ivrs,
            ) {
                return Err(Error::Platform);
            }
            if !crate::board::LAUNCH_CONTRACT.split(|&b|b==b'\n')
                .any(|line|line==b"emulated-dma=direct-coherent-root-pci-v2") {return Err(Error::Platform);}
            Ok(Self { tables, vfio_a2000: false, vfio_intel: false })
        }
        /// The sealed launch proof binds QEMU's direct guest-physical DMA path
        /// to the isolated A2000 group under the host IOMMU. No guest remapper,
        /// migration, RAM hotplug or firmware reconfiguration is admitted.

        pub(crate) fn from_vfio_contract(interpreter:&'a Interpreter<'_>,
            _: &crate::boot_launch::VerifiedNvidiaDma) -> Result<Self,Error> {
            let tables=interpreter.dma_tables().map_err(|_|Error::Firmware)?;
            let ivrs=interpreter.has_table(b"IVRS").map_err(|_|Error::Firmware)?;
            if !super::supported_inventory(tables.iort.is_some(),tables.dmar.is_some(),tables.viot.is_some(),ivrs) {
                return Err(Error::Platform);
            }
            Ok(Self {tables,vfio_a2000:true,vfio_intel:false})
        }
        pub(crate) fn from_intel_contract(interpreter: &'a Interpreter<'_>,
            _: &crate::boot_launch::VerifiedIntelGpu) -> Result<Self,Error> {
            let tables=interpreter.dma_tables().map_err(|_|Error::Firmware)?;
            let ivrs=interpreter.has_table(b"IVRS").map_err(|_|Error::Firmware)?;
            if !super::supported_inventory(tables.iort.is_some(),tables.dmar.is_some(),tables.viot.is_some(),ivrs) {
                return Err(Error::Platform);
            }
            Ok(Self {tables,vfio_a2000:false,vfio_intel:true})
        }
        pub(crate) fn validate_device(
            &self,
            device: &crate::pci_device::Device<'_>,
        ) -> Result<(), Error> {
            let address = device.address();
            let root = device.root();
            // Emulated endpoints are root-attached. The VFIO proof admits only
            // the A2000 behind its exclusively claimed dedicated bridge.
            if address.segment != 0
                || address.bus != if self.vfio_a2000 { 1 } else { 0 }
                || root.segment() != 0
                || root.base_bus() != 0
                || root.namespace_dma().windows().any(|w| w.translation != 0)
            {
                return Err(Error::Platform);
            }
            if self.vfio_intel && !super::intel_endpoint(address.bus,address.device(),address.function(),
                device.config_read(0,aluminos_acpi::host::Width::U32).map_err(|_|Error::Device)?) {
                return Err(Error::Platform);
            }
            if !self.vfio_a2000 && !self.vfio_intel {
                let id=device.config_read(0,aluminos_acpi::host::Width::U32).map_err(|_|Error::Platform)?;
                if !super::ui_emulated_endpoint(address.bus,id) {
                    let class = device.config_read(8,aluminos_acpi::host::Width::U32).map_err(|_|Error::Platform)? >> 8;
                    let sub = device.config_read(0x2c,aluminos_acpi::host::Width::U32).map_err(|_|Error::Platform)?;
                    let wifi = aluminos_iwlwifi::supports((class >> 16) as u8, (class >> 8) as u8,
                        id as u16, (id >> 16) as u16, Some((sub as u16, (sub >> 16) as u16)));
                    if class != 0x0c0330 && !wifi { return Err(Error::Platform); }
                }
            }
            if self.vfio_a2000 && !super::vfio_endpoint(address.device(),address.function(),
                device.config_read(0,aluminos_acpi::host::Width::U32).map_err(|_|Error::Device)?) {
                return Err(Error::Platform);
            }
            Ok(())
        }
        // Conservative supported software aperture, not a hardware width claim.
        pub(crate) fn address_bits(&self) -> u8 {
            40
        }
        pub(crate) fn tables(&self) -> &DmaTables<'a> {
            &self.tables
        }
        pub(crate) fn aperture(&self) -> (u64, u64) {
            (0, 1u64<<40)
        }
        pub(crate) fn default_coherence(&self) -> Option<bool> {
            Some(true)
        }
        pub(crate) fn validate(&self, pending: &PendingDomain) -> Result<(), Error> {
            if pending.coherence != Coherence::FirmwareCoherent
                || !matches!(pending.topology, Topology::NoRemappingTableReported)
            {
                return Err(Error::Platform);
            }
            Ok(())
        }
    }
}

/// Root-bus emulated devices using the q35 coherent DMA domain. Physical
/// graphics functions require their own assignment and DMA contracts.
pub(crate) fn ui_emulated_endpoint(bus:u8,id:u32)->bool {
    bus==0 && ((id&0xffff==0x1af4 && matches!(id>>16,0x1041|0x1042|0x1050|0x1052|0x1059)) || matches!(id,0x000d1b36|0x00101b36|0x293e8086))
}

/// Both functions are authenticated members of the pinned VFIO group.
pub(crate) fn vfio_endpoint(device:u8,function:u8,id:u32)->bool {
    device==0 && matches!((function,id),(0,0x253110de)|(1,0x228e10de))
}

/// Separate sealed Intel proof cannot admit the A2000 or an emulated endpoint.
pub(crate) fn intel_endpoint(bus:u8,device:u8,function:u8,id:u32)->bool {
    bus==0 && device<32 && function==0 && matches!(id, 0x7d518086 | 0xb0808086)
}
