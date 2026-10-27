# ADR0046: Native network adapter and shared retained virtio transport

Status: implemented; focused Spark2 host models and actual x86 kernel compile/link
fixture passed. Network proof minting, parent wiring/policy and guest acceptance
remain inactive and parent-owned.
Date: 2026-10-26.

## Decision and exact APIs

Move the accepted input adapter's Backend, Memory, scalar helpers and IRQ guard
into `kernel/src/virtio_device.rs`. There is one native unsafe Transport impl and
one QueueMemory impl, used by both actual virtio drivers. No new DMA addressing,
MMIO construction, queue engine or authority-bearing public adapter is added.

`input_device::{NativeInput, initialize}` and its InputSource implementation keep
their public signatures, event budget cap (256), queue bound (64), reset bound
(100,000), capabilities, LED behavior and native error handling. Existing scalar
host tests retain their input_device names as aliases of the shared implementation.

New native API:

```rust
net_device::initialize(
    host: &'static BootstrapHost,
    device: Device<'static>,
    frames: &'static Frames,
    interpreter: &'static Interpreter<'static>,
    launch: &boot_launch::Verified,
) -> Result<net_device::NativeNet, aluminos_virtio::Error>
```

NativeNet implements `aluminos_net::NetworkDevice` with mac_address, transmit and
poll, delegating to the real `aluminos_virtio::net::Driver<Backend, 64>`. There is
no backend, queue, shutdown or reclaim escape API. Initialization and transmit
are IRQ masked; poll keeps IRQs masked across the synchronous receive callback,
which may allocate a retained CPU Frame copy. Poll caps the caller budget at 256;
the core also caps each actual queue pass. This does not install an IRQ handler.

Shared prepare authenticates host ownership, permanently retains the genuine
Device and admitted Domain, obtains exclusive genuine BAR handles, refuses live
MSI/MSI-X, and enables memory decode. Allocations remain IRQ-masked, zeroed owned
Pages mapped by that Domain and published into genuine DeviceBuffer ownership.
Only bounded U16 scalar access is exposed; U32 fields use the existing checked
little-endian two-half composition. No raw address grants authority. Net packet
copy uses this path without adding U8 DMA access. All existing quarantine and
publication/acquisition/MMIO barrier obligations remain unchanged.

## Distinct firmware handoff authorization

`input_handoff::claim(host, root, inventory, index, &VerifiedInputHandoff, stage)`
is unchanged. The new `claim_network` has the same signature except its proof is
`&boot_launch::VerifiedNetworkHandoff`. The parent-provided private-unit-field
proof type has no minting path in current capture; this change creates none.

Internally, crate-private `FirmwareHandoff<'a>` is either Input with a borrowed
VerifiedInputHandoff or Network with a borrowed VerifiedNetworkHandoff. Internal
pci_device claim and Host admission accept only this closed enum, not caller IDs.
Host checks genuine inventory vendor 1af4 and the proof-selected device 1052/1041
before mapping configuration or any PCI_CFG access. The complete existing live
identity/class/header/subsystem/BAR checks still apply. Reset reauthenticates the
selected device ID and the complete conventional capability chain.

The same exclusive unsized token, authenticated PCI_CFG status window, initial
status zero requirement, finite reset (1024 reads), token-bound reset receipt,
verified BME clear, sizing/translation/exclusion checks and B1 shared-admission
poisoning are reused. Failure before reset proof cannot clear BME; failure after
mutation cannot release the claim. Ordinary claim still requires BME off. The
new diagnostic stage is NetworkReset; InputReset remains unchanged.

Common register minimum remains 56 bytes with the same alignment, overflow and
measured-BAR bounds. Device-specific config checking remains in the shared Modern
core: input requires 136 bytes, network six, with exact profile identities and
feature negotiation. Handoff's common-register validation is not substituted for
that later device-config validation. Input's selector/config behavior is unchanged.

The parent must separately authorize a v3 closed platform using ADR0044 CODE
`6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4`, suppressed NIC
option ROM, fresh pristine VARS, exact frozen ROM/emulator set and closed generated
FAT/boot chain. Current v2 input proof does not grant network handoff. This adapter
cannot establish historical DMA safety from status zero, BME clear or late reset.

## Verification and remaining integration

All execution was isolated on Spark2 in
`/home/crab/Projects/AluminOS-runs/net-adapter-0046/`, nightly-2026-10-26, max eight
jobs. Local records are `tests/net-device/evidence/`.

- Initial red: new network handoff model failed to compile for missing reset_for.
- Green: 29 focused host tests (8 input/network handoff, 6 shared scalar/input
  adapter, 3 DMA admission, 11 PCI transactions including B1, 1 packet/scalar
  composition). The packet model checks exact odd-length publication, no padding
  exposure, in-flight buffer exclusion, completion access and quarantine.
- Behavioral red/green: substituting 1052 for the Network kind makes its positive
  test fail; restoring 1041 passes. Originals are restored in finally blocks.
- Compile-negative: the real claim_network function cannot satisfy a pointer
  taking VerifiedInputHandoff (E0308). The full compiler types distinguish the
  two proofs. The first evidence-script assertion expected untruncated diagnostic
  text; the compiler had shortened it, so the full type artifact was retained and
  the script assertion corrected. No implementation failure was hidden.
- Actual x86 kernel release compile/link with build-std=core,alloc and test-input
  succeeded in 10.47s. Retained ELF symbols include both NativeInput and NativeNet
  methods, network claim, shared Backend/Memory and real split-queue code. Static
  function pointers force code generation without invoking or fabricating any
  authority. No native runtime execution is claimed by host models or this link.

The compile-only fixture injects `mod virtio_device; mod net_device;` and the
`aluminos-net` kernel dependency **only into the disposable remote tree**. Parent
must add those declarations/dependency to integrate this patch; production
main.rs, Cargo manifests, boot_launch, boards, harness and policy are untouched.
The fixture also registers standalone host targets only in the remote manifest.
Existing build warnings remain; they are recorded in the link log.

Unsafe syntax moved, not duplicated: input_device now zero; virtio_device has two
unsafe impls and two unsafe blocks (the accepted scalar accesses); net_device,
input_handoff and pci_device have zero. acpi_host remains 26 unsafe blocks, eight
unsafe functions and two unsafe impls, with none added here. Parent owns policy
accounting. No ARM target, QEMU/guest, local build/test, subagent or commit ran.
