# Native PCI discovery

`aluminos-pci` is a dependency-free, allocation-free `no_std` inventory library
with `forbid(unsafe_code)`. It follows the descriptor/authority separation used
by `drivers/display`.

## Frozen integration surface

```rust,ignore
impl aluminos_pci::ConfigRead for NativeConfigReader<'_> {
    type Error = NativeError;
    fn read(&mut self, address: aluminos_pci::Address,
            offset: usize, width: aluminos_pci::Width)
            -> Result<u32, NativeError> {
        // Convert address via firmware host::PciAddress::new and Width via match.
        // Use the parent's real authorized direct configuration reader.
        // Preserve errors; do not turn failed mappings/reads into absent devices.
        self.read_native(address, offset, width)
    }
}
```

Project each actual `firmware::pci::PciRoot` as follows:

1. Keep only `ResourceKind::Bus` windows. Convert the validated `bus_start`
   and checked `bus_start + length - 1` to `u8`, then `BusWindow::new(start, end)`.
2. Retain those window arrays for the entire scan. Construct
   `Root::new(pci_root.segment(), pci_root.base_bus(), &windows)`.
3. Call `enumerate(&mut reader, &roots, Limits::default(), |function| { ... })`.
   The callback borrows one complete `Function`; copy it if retention is needed.
4. Handle both `Ok(Summary)` and `Err(Failure { error, address, completed })`.
   Prior callbacks are partial results, not a successful whole-machine scan.

No firmware dependency or MMIO implementation is duplicated here. MCFG coverage,
ACPI window provenance, native read authorization, access ordering and topology
serialization remain parent responsibilities. Firmware already provides checked
`PciRoot::configuration_address` and `Mcfg::configuration_address`. Root bus
windows do not themselves prove MCFG coverage. An uncovered access must fail.
The parent adds the package to its workspace/dependencies; this change deliberately
does not edit workspace files or create a nested workspace.

## Coverage and limits

Only firmware-configured conventional PCI topology is enumerated. Each root's
base bus is scanned, then only secondary buses reached through type-1 bridges.
The complete secondary..subordinate interval must fit root windows (including
holes) and its parent bridge interval. Sibling intervals must not overlap, and
no scheduled bus may appear within a new child interval. Each root has a fixed
256-entry queue. Root windows must be disjoint within a segment before any read.
No numeric host bridge address or board knowledge exists in this crate.

Function zero's multifunction bit gates functions 1..7. Vendor `0xffff` is absent;
CRS vendor `0x0001` returns `NotReady` for an owner-controlled retry policy.
Unknown header types, including CardBus, return `UnsupportedHeader`. A bridge
with secondary=subordinate=0 is inventoried as unconfigured and not followed;
its primary value is not used. Bus numbering and resource assignment are not
performed. ARI, SR-IOV virtual functions, PCIe extended capability lists, hotplug,
and concurrent device reconfiguration are outside this scan contract.

Defaults bound the whole scan to 16 roots, 256 started buses, 65536 published
functions and 1000000 attempted reads. A conventional capability list has at
most 48 aligned entries; malformed pointers, cycles, known payload overlaps,
truncated decoded structures, and explicit budget exhaustion fail the function.
Unknown capabilities preserve ID/offset/next; their payload extent is unknown.
The library does not promise semantic validation of every unknown capability.
`Summary.roots` and `buses` count starts; `functions` counts delivered callbacks;
`reads` includes failed attempts. Failure `address` is the most recent attempted
function, or None before reads (including overlapping-root validation). This is
context, not a claim that a budget failure originated in that device.

Inventory includes IDs, revision/class, command/status, subsystem IDs for type 0,
raw BAR slots, bridge numbers, conventional capability headers, virtio region
metadata and MSI-X table/PBA references. Modern virtio IDs identify net=1,
block=2 and input=18; transitional IDs retain subsystem evidence. Identification
is not successful transport negotiation. Reserved virtio types/BAR indices are
opaque `Other` entries. Multiple supported capabilities retain list order.
The PCI-config-access capability's data aperture is never read.

## Authority boundary

BAR slots have no inferred size: zero can mean unassigned, and a 64-bit BAR uses
two slots. Neither a BAR value nor a virtio region length proves a BAR extent.
MSI-X and virtio BAR indices are reported metadata; a later owner must validate
BAR kind, reject a reference to the upper slot of a 64-bit BAR, prove its complete
extent and translation, and acquire exclusive device/mapping/interrupt/DMA
resources. No sizing writes, command writes, bus-master enable, MSI-X enable,
interrupt delivery, DMA, virtqueue setup or input/net/block I/O occur here.

## Evidence

See [evidence/README.md](evidence/README.md), [source anchors](evidence/sources.md)
and [ADR0026](../../adr/0026-pci-discovery.md). The saved tests use a synthetic
configuration reader. Genuine live inventory through the parent's native reader
is still required; these results do not claim a working PCI device driver.
