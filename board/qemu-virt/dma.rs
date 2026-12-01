//! Board-local QEMU direct coherent PCI contract. No actual-hardware fallback.
//! Specification and launch trust boundary: ADR0031.
#[cfg(not(test))]
pub use native::Platform;

/// Numeric firmware inventory gate only; never creates platform authority.
pub(crate) fn supported_inventory(iort: bool, dmar: bool, viot: bool, ivrs: bool) -> bool {
    iort && !dmar && !viot && !ivrs
}

/// Numeric discovery only. The closed virt board admits exactly one ITS;
/// authentic table and launch ownership must be supplied by Platform below.
pub(crate) fn its_address<'a>(identifier: u32,
    entries: impl IntoIterator<Item=aluminos_acpi::interrupts::Entry<'a>>)
    -> Option<u64> {
    let mut found = None;
    for entry in entries {
        if let aluminos_acpi::interrupts::Entry::GicIts { id, address } = entry {
            if id != identifier || address == 0 || address % 65536 != 0
                || address.checked_add(131072).is_none_or(|end| end > 1 << 40)
                || found.replace(address).is_some() {
                return None;
            }
        }
    }
    found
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
        acpi: &'a aluminos_acpi::Acpi,
    }
    impl<'a> Platform<'a> {
        /// This board's launch contract admits emulated endpoints only. An
        /// Intel VFIO domain requires its own reviewed hardware/DMA contract.
        pub(crate) fn from_intel_contract(_: &'a Interpreter<'_>,
            _: &crate::boot_launch::VerifiedIntelGpu) -> Result<Self, Error> {
            Err(Error::Platform)
        }
        /// The virt launch contract has no assigned NVIDIA PCI group.

        pub(crate) fn from_vfio_contract(_: &'a Interpreter<'_>,
            _: &crate::boot_launch::VerifiedNvidiaDma) -> Result<Self, Error> {
            Err(Error::Platform)
        }
        /// # Safety
        /// Caller validated the trusted bootloader-delivered harness module against
        /// this exact board/QEMU executable+version and complete immutable launch
        /// allowlist. It proves QEMU's direct coherent emulated PCI address space:
        /// no IOMMU/remapper (even unreported), passthrough/vfio/vhost/user devices,
        /// hotplug, bridges, firmware reconfiguration or external DMA backends.
        /// All DMA endpoints are the reviewed built-in virtio devices attached to
        /// the primary root. The module is launch provenance, not a hardware
        /// attestation. Missing/mismatched provenance MUST NOT call this function.
        /// Keep the launch/memory path immutable for all domains, including leaks.
        /// Authentic interpreter must belong to that boot, with retained tables.
        /// The reviewed virt/KVM GICv3 launch also supplies the emulated ITS with
        /// coherent table access to the same guest RAM; no passthrough/vLPI table
        /// backend or independently configured interrupt remapper is admitted.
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
            Ok(Self { tables, acpi: interpreter.acpi() })
        }
        /// The same pinned virt/KVM launch provides the built-in virtual ITS.
        /// Its table accesses use coherent guest RAM and its TRANSLATER is in
        /// the direct guest physical namespace. This does not generalize the
        /// PCI coherence result to arbitrary physical interrupt controllers.
        pub(crate) fn its_address(&self, identifier: u32) -> Result<u64, Error> {
            let madt = aluminos_acpi::interrupts::Madt::parse(self.acpi.madt())
                .map_err(|_| Error::Firmware)?;
            super::its_address(identifier, madt.entries()).ok_or(Error::Platform)
        }
        pub(crate) fn validate_device(
            &self,
            device: &crate::pci_device::Device<'_>,
        ) -> Result<(), Error> {
            let address = device.address();
            let root = device.root();
            // Direct-attached primary-root functions only. Unknown bridges and
            // firmware translations cannot be reconciled with this board contract.
            if address.segment != 0
                || address.bus != 0
                || root.segment() != 0
                || root.base_bus() != 0
                || root.namespace_dma().windows().any(|w| w.translation != 0)
            {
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
            (0, 1u64 << 40)
        }
        pub(crate) fn default_coherence(&self) -> Option<bool> {
            None
        }
        pub(crate) fn validate(&self, pending: &PendingDomain) -> Result<(), Error> {
            if pending.coherence != Coherence::FirmwareCoherent
                || !matches!(pending.topology, Topology::ItsOnly(_))
            {
                return Err(Error::Platform);
            }
            Ok(())
        }
    }
}

// This board's sealed DMA contract admits only its emulated devices.
pub(crate) fn intel_endpoint(_bus: u8, _device: u8, _function: u8, _id: u32) -> bool { false }
