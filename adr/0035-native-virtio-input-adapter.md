# ADR0035 · Native virtio input adapter

Status: adapter implemented; Host/Device admission patch staged separately for
parent coordination. Freestanding fixture links verified, guest execution pending.

## Decision

`kernel/src/input_device.rs` implements the actual virtio core's unsafe Transport
and QueueMemory contracts once for both selected architectures. There are no
architecture selectors, guest addresses, raw MMIO pointers, lifetime casts or
fabricated ownership capabilities in the adapter.

The frozen parent interface is:

```rust
pub fn initialize(
    host: &'static BootstrapHost,
    device: Device<'static>,
    frames: &'static Frames,
    interpreter: &'static Interpreter<'static>,
    launch: &Verified,
) -> Result<NativeInput, aluminos_virtio::Error>;
```

Parent retains the genuine Host, Frames owner/Active and Interpreter permanently.
The adapter checks `Device::belongs_to(host)` before allocation, consumes and
permanently retains the actual Device with Box::leak, admits a Domain through
Verified::platform and permanently retains that actual Domain too. A forgotten
reference is not the retention mechanism. Shared Device BAR borrows coexist with
Domain; every acquired bounded BAR is retained with ManuallyDrop. An unavailable
required BAR makes core capability discovery fail rather than constructing MMIO.

The sole boot thread calls this interface. A RAII guard uses the authenticated
Host's existing disable_interrupts/restore_interrupts methods around initialization
and every queue allocation. No Host state borrow spans calls back into the Host.
DeviceBuffer scalar accesses use native volatile methods. Full U32 alignment and
bounds are checked before either U16 access. Little-endian U32 fields compose
ordered low/high U16 values only under core protocol ownership; used.idx and
avail.idx remain single U16 accesses. This assumes no atomic U32 synchronization.
All publication/acquisition/doorbell ordering uses arch::dma hardware barriers.

Allocate authentic Frames Pages, map through this Domain, zero the complete CPU
buffer, publish, and only then expose DeviceBuffer::address().get(). Every
published owner is retained even if a later validation/allocation/initialization
fails. Unpublished mapping failure may release Pages because no DMA address was
exposed. Domain::map_owned semantics are unchanged. There is no reclaim or
completion API here; neither FAILED nor a queue completion proves DMA quiescence.

## Narrow admission API

Domain adds `belongs_to(&Device)` using pointer identity of the actual Device,
and `enable_bus_master()` forwarding through that Device. The staged fixture adds
Device::belongs_to(&BootstrapHost), Device::enable_bus_master(&Domain), and
Host::device_enable_bus_master(&FunctionToken). No caller supplies numeric BDF or
raw config authority. Host validates a healthy retained mapped claim, disabled DMA
translation state and a live BAR borrow. The finite PCI capability walk rejects
malformed lists and enabled MSI/MSI-X; only a verified command write enabling BME,
retaining memory decode and disabling INTx returns success. Mutation failure
marks the function unhealthy and quarantines decode; failed quarantine poisons
Host admission. Adapter also rejects live MSI/MSI-X before memory decode.

The exact Host/Device proposal is in
`tests/input-device/evidence/admission-fixture.patch`; it was applied only in the
isolated Spark3 fixture, not to shared Host/Device source by this task. Parent owns
coordination with the concurrent first-claim Native(Denied) diagnosis and final
Host/Device merge. A BME command readback is admission, not evidence of completed
DMA or delivered input.

## Native input boundary

Actual `Driver::<Backend, 64>::initialize` performs discovery, reset, negotiation,
queue creation and status transition. Reset is bounded to 100000 status reads.
NativeInput implements actual InputSource capabilities/poll/set_led; poll clamps
each call to 256 device events and forwards complete native batches unchanged.
The core handles finite protocol errors, resynchronization and fail-closed
quarantine. Parent interprets keys, applies screen scaling and owns desktop/QMP
integration. Initialization errors collapse native detail to Backend; detailed
first-claim diagnostics remain in the parent's device discovery path.

## Verification and limits

See `tests/input-device/evidence/README.md`: Spark3 only, isolated source copy,
maximum eight jobs; six new adapter tests and three admission-fixture tests,
sensitivity failures followed by restored passes, sixteen existing core tests,
and both complete freestanding kernel ELF links with retained adapter entry
points and no undefined symbols. No QEMU, local builds, Spark1, agents or commits.

This adapter adds exactly four unsafe code keywords: two trait implementations
and two bounded scalar DeviceBuffer call sites. Domain methods add zero; dma.rs
remains at seven. The proposed Host/Device patch adds zero. New Rust tests add zero.

Host tests exercise numeric checks and the proposed PCI transaction. ELF linking
proves native type/lifetime and code-generation integration, not execution of
Frames allocation, BME on hardware, DMA completion, interrupts or input delivery.
Real input event execution on both guests remains parent-owned and unverified by
this tranche. Shared main/workspace/policy wiring is deliberately parent-owned.
