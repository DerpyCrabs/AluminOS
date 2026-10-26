# Source anchors reviewed 2026-10-26

- Local `firmware/acpi/src/pci.rs`: `PciRoot::{segment,base_bus,windows,
  configuration_address}`, `validate_root`, `Mcfg::{parse,configuration_address}`.
  Root evidence is namespace-derived; MCFG addressing is bus-zero-relative.
- Local `firmware/acpi/src/host.rs`: `PciAddress::new`, `Width::bytes`, `Host::pci_read`.
  The new crate mirrors the address/width vocabulary without linking firmware.
- Local `drivers/display/src/lib.rs`: `forbid(unsafe_code)` and numeric descriptors
  distinct from device ownership. No existing file was modified by this component.
- [OASIS Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html):
  sections 4.1.2 (PCI identification), 4.1.4 (vendor capability layout),
  4.1.4.1 (reserved types/BARs, longer structures), 4.1.4.4 (notification
  multiplier), 4.1.4.7 (64-bit shared-memory metadata), 4.1.4.9 (configuration
  aperture side effects), 4.1.5.1.2 (MSI-X), and chapter 5 device IDs.
  Reviewed through the web tool. This informs metadata decoding, not device setup.
- PCI Local Bus Specification revision 3.0: chapter 6 Configuration Space,
  especially 6.2 configuration header and 6.8 capabilities/MSI-X; PCI-to-PCI
  Bridge Architecture Specification revision 1.2: type-1 configuration header,
  primary/secondary/subordinate bus registers. These are specification anchors,
  not a claim that a licensed full specification was fetched during this task.
- [Linux UAPI PCI register definitions](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/linux/pci_regs.h),
  inspected through the web tool as primary implementation corroboration:
  `PCI_HEADER_TYPE`, `PCI_STATUS_CAP_LIST`, `PCI_CAPABILITY_LIST`,
  `PCI_PRIMARY_BUS`, `PCI_SECONDARY_BUS`, `PCI_SUBORDINATE_BUS`,
  `PCI_CAP_LIST_ID/NEXT`, `PCI_CAP_ID_VNDR`, `PCI_CAP_ID_MSIX`,
  `PCI_MSIX_FLAGS_QSIZE`, `PCI_MSIX_TABLE`, `PCI_MSIX_PBA` and BIR masks.
  No implementation source was copied. This mutable URL is a corroborating
  reference, not a pinned vendored dependency.

The UEFI ACPI 6.5/6.6 device-configuration HTML endpoints returned an internal
fetch error in the web tool; ACPI boundary checks were reviewed in the actual
local firmware implementation instead. No claim of newly fetched ACPI text.
