# ADR-0028: ACPI DMA evidence before native domain admission

Status: prerequisite implemented, integration and hardware admission pending,
2026-10-26. Scope: only new `firmware/acpi/src/dma.rs`, its integration test,
and this ADR. No export, architecture, memory, policy or driver changes.

## Decision

`dma::evaluate(RootInput, pci::DmaTables)` validates bounded numeric evidence
and returns `Result<PendingDomain, DmaError>`. **There is no admitted result.**
The output cannot mint a `DmaAddr`, map pages, enable bus mastering or authorize
DMA. Fabricating these public numeric structs cannot fabricate a capability.
This is the next prerequisite for virtio input/net/block on both targets, not
a driver or hardware acceptance claim. Parent full-ACPI runtime currently has
an unresolved NOT_FOUND root-extraction diagnostic and no DMA consumers.

Use the existing `PciRoot` getters: segment and authorized `_CRS` bus range,
`coherent()` and a bounded collection of `dma_windows()`. Pass the requester's
actual 16-bit bus/device/function ID. Preserve the original root and table
owners for subsequent admission; the summary is not a replacement for them.
`RootInput` is explicit numeric input so host tests need no interpreter, fake
Host or forged private `PciRoot`. A later adapter must bind it to the actual
root/device; MCFG coverage alone is insufficient. No generic code recognizes
QEMU, a machine name, fixed RAM aperture or familiar physical address.

Supported IORT subset: table revision 3, PCI RC revision 3, ITS revision 1,
one RC per segment and one ITS identifier per group. Follow the selected RID
through its inclusive input interval to the referenced ITS node and translated
interrupt DeviceID. Check every supported node and edge, not only the selected
path. An ITS route supplies **interrupt routing**, never memory translation.
Reject SMMUs, other node types/revisions, ATS, multiple roots per segment,
multi-ITS groups, missing RID coverage, duplicate identifiers, overlapping
input intervals, invalid references, cycles, arithmetic overflow, invalid
coherence combinations and unknown/reserved bits. These are explicit subset
restrictions, not claims that all rejected firmware is invalid.

The limits are 64 KiB/table, 64 nodes, 64 mappings/root, 16 local DMA windows.
No heap, recursion, unbounded graph walk, unsafe code or hardware access.
References must name exact node starts. Nodes must consume the table exactly;
this subset requires the node array at 48 and RC mappings immediately after
the 36-byte RC header. Unsupported padding/layouts fail closed. Table length,
signature and checksum are validated before payload decoding. Any DMAR or VIOT
presence vetoes this direct-only path after header validation; their scopes
and translation hardware are deliberately not interpreted or configured.
An invalid remapping table also fails, never becomes absence.

Local `_DMA` windows must be nonempty memory ranges with checked child and
translated parent endpoints and no overlap on either side. Nonzero positive
translation remains numeric evidence; no returned value is a device address.
Signed/wrapping translations are unsupported. `address_bits` optionally supplies
an independently obtained root limit, combined with IORT's limit by minimum;
zero/>64 are rejected, unknown remains unknown. Local child-side windows must
fit the known limit. Actual mapped extents still require complete CPU-physical,
root-aperture and device-mask checks. `_CCA=0` or IORT noncoherence fails this
initial coherent-only path; missing `_CCA` is not silently made coherent.

## Pending obligations and minimum paired adapter contract

Three typed obligations are always returned, including for the ARM virt-shaped
RC→ITS fixture and q35-shaped absence of IORT/DMAR/VIOT:

1. `ResolveAncestorDmaAndEffectiveCca`: evaluate applicable namespace ancestry,
   compose supported DMA translations and resolve effective coherence. Current
   getters describe local `_DMA` and optional `_CCA` only. Absent local `_DMA`
   does not prove an unrestricted identity aperture. The Intel ACPI default for
   absent `_CCA` may be applied by the appropriate platform adapter after
   inheritance resolution; it is not a generic ARM or all-x86 default.
2. `EstablishMemoryPathAndCachePolicy`: bind the root/RID to an actual platform
   DMA path and authoritative control state. Establish direct translation (or
   later own/configure a remapper), aperture, coherence, CPU mapping attributes,
   and relevant PCI ATS/PASID state before enabling a driver. Table absence
   reports absence only. `DmaTables` is not an inventory of every possible
   remapper (for example IVRS); the adapter must reject unknown platforms or
   missing evidence. Neither CPUID nor a raw PA proves a PCI memory path.
3. `RetainOwnedPagesAndEnforceDeviceAddressLimit`: a native mapper consumes or
   retains authentic `OwnedPages` and domain ownership, checks full extents,
   aliases, alignment and the device DMA mask. `NumericFramePool::FrameLease`
   accounts for numeric allocations only; it is not authentic RAM ownership.

Implement the same small interface in both arch backends before consumers
(names below are a proposed contract, not APIs supplied by this change):

- `admit(root, requester, evidence, owned_platform_state) -> NativeDmaDomain`:
  private constructor, stable requester/domain identity and immutable effective
  translation/cache policy. A pending obligation cannot be cleared by passing
  a public boolean. Keep PCI bus mastering disabled until admission/mapping.
- `map_owned(domain, OwnedPages, direction, device_mask) -> DmaLease`: retain
  pages plus CPU mapping and domain through device use. Only this mapper may
  construct memory's currently opaque `DmaAddr`. `PhysAddr` is CPU physical;
  `DmaAddr` is device-visible bus/IOVA and domain-bound; neither is CPU VA.
  Even numerically equal direct addresses require the admitted mapping.
- `publish(lease)` / `acquire(completion, lease)`: exclusive CPU↔device ownership,
  direction-aware cache synchronization and DMA release/acquire ordering.
  No Rust reference to device-owned mutable bytes. Use bounded volatile/raw
  queue access behind the native owner, validate completion IDs/lengths before
  ownership returns. Coherence eliminates cache maintenance only when the
  effective attributes/path justify it; it never eliminates ordering.
- ARM: require owned Normal WB/shareable RAM with the admitted coherent path;
  publish queue data before availability using a DMA release barrier (e.g.
  `dmb oshst`), order availability before doorbell with the appropriate full
  DMA/MMIO barrier, and acquire completed device data with `dmb oshld` after
  the observed completion. The backend must choose a sufficient shareability
  domain for the admitted path; compiler fences alone are insufficient.
- x86: require effective WB RAM (PAT/MTRR and alias checks) plus the established
  coherent platform path. Implement compiler ordering and required hardware
  fences for queue publication/acquisition and UC MMIO notifications; a full
  `mfence` is a conservative initial barrier. Do not generalize WB ordering to
  WC/non-temporal accesses. Noncoherent paths fail until cache maintenance is
  implemented on both sides of ownership transfer.
- Retain every in-flight lease through reset, panic/unwind and error paths.
  Completion alone permits recycling only after validated ownership transfer;
  teardown must prove device quiescence before pages/domain can be released.
  If quiescence cannot be proved, quarantine/retain, never return pages from
  Drop while hardware might still access them.

This leaves a concrete architectural blocker: neither ISA alone specifies a
universal PCI host bridge identity-DMA proof. The platform adapter must supply
that evidence/control-state contract. No generic fallback to `PA == bus`, no
fabricated successful domain and no whole hypervisor implementation here.

## Sources and verification

Normative anchors:

- [ACPI 6.5 §§6.2.4, 6.2.17, 6.4](https://uefi.org/sites/default/files/resources/ACPI_Spec_6_5_Aug29.pdf):
  `_DMA` child-side ranges, `_CCA` inheritance/platform rules and resource
  translation. §5.2.32 defines VIOT; presence requires proper configuration.
- [Arm DEN0049, IORT](https://documentation-service.arm.com/static/620a5ac19ae8726b321112e3?token=):
  ID mapping format, memory access properties/CPM/DACS and PCI root complex
  layout. The supported E.b layouts use table revision 3 / RC 3 / ITS 1.
  These describe topology and firmware attributes, not live SMMU control state.
- [Intel VT-d architecture, §8](https://www.intel.com/content/www/us/en/content-details/774206/intel-virtualization-technology-for-directed-i-o-architecture-specification.html):
  DMAR reporting is distinct from remapping-unit configuration.
- [Arm architecture reference](https://developer.arm.com/documentation/ddi0487/latest)
  (memory ordering/barriers), [Intel SDM](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html)
  (memory types/order/fences), and [Virtio 1.2 §§2.7, 3, 4.1](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)
  constrain the later publication, completion and reset implementation.

[QEMU 8.2.2 IORT builder](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/virt-acpi-build.c#L274-L424)
corroborates the fixture layout only; it is not normative admission authority.
Tests include a nonidentity interrupt DeviceID so RID equality cannot be assumed.

Verification runs exclusively in isolated Spark3 directory
`/home/crab/Projects/AluminOS-runs/dma.LRK8eJtA`, nightly-2026-10-26.
Only that remote copy receives `pub mod dma;` in the existing library root.
Initial red: `cargo test -p aluminos-acpi --test dma` fails unresolved `dma`
before implementation/export. Green: all 11 focused DMA tests pass, plus
`cargo check -p aluminos-acpi --lib --target aarch64-unknown-none` and the same
check for `x86_64-unknown-none`. Tests cover pending obligations, translation
bounds/overlap, coherency, widths, inclusive RID mapping, remapping veto,
truncations, bad checksums, references/cycles, unsupported types/revisions,
duplicate roots/edges, overflow and capacity. No guests, local builds, commits,
existing local file edits or vendored edits. No hardware acceptance claim.

## Addendum: authenticated namespace evidence (2026-10-26)

The native runtime baseline is accepted at `f9bb112`. This bounded follow-up
changes `firmware/acpi/runtime.c`, `src/pci.rs`, and adds
`tests/namespace_dma.c`; prior `src/dma.rs` and `tests/dma.rs` are preserved.
Parent continues to own workspace, policy, PCI inventory and guest wiring.
Earlier statements about an unresolved runtime diagnostic and local-only
namespace evidence describe the preceding stage, not this implementation.

`PciRoot::namespace_dma() -> NamespaceDma<'_>` borrows the authentic root and
has no public constructor or fields. Its five getters are `root()`,
`coherent()`, `examined_nodes()`, `dma_definitions()` and `windows()`.
The view preserves the root binding; copying its numeric outputs is not a
substitute for retaining it. Existing APIs, including local `dma_windows()`,
retain their signatures. `coherent()` now correctly implements ancestor
precedence: the highest defining device's `_CCA` is inherited, and overridden
descendant methods are not evaluated. It remains `None` when absent; no
architecture default is supplied. This corrects the prior nearest-ancestor
implementation according to ACPI 6.5 §6.2.17.

Production root enumeration follows pinned uACPI parent links, bounded to 32
namespace nodes including the root device. It checks device object types,
uses non-upward-searching `uacpi_namespace_node_find` to establish local
presence, then evaluates with the pinned integer/resource APIs. Only lookup
`NOT_FOUND` is absence; any evaluation error, including `NOT_FOUND`, propagates
with the applicable stage/node diagnostic. A defined `_DMA` requires a local
`_CRS` definition. Scope containers are traversed but not interpreted as bus
devices. No namespace pointers cross the C/Rust ABI.

Each defined `_DMA` contributes at most 16 fixed positive producer memory
windows. Composition proceeds from the PCI root toward namespace ancestors:
additive unsigned offsets, disjoint child and translated ranges, checked
exclusive endpoints, and complete containment of each translated child window
in exactly one parent window. Empty, non-memory, subtractive, resource-source,
consumer, wrapping, overlapping, partial-coverage and split-window cases fail
closed. These are subset restrictions, not claims that all rejected firmware
is invalid. Absent definitions add no firmware constraint at that hop;
zero definitions is explicit absence, not an authenticated universal identity
memory path. The composed result is firmware numeric evidence only.

The normalized private record is now 1976 bytes (C and Rust size assertions),
with completion/count validation before constructing any returned `PciRoot`.
The evidence is a configuration snapshot. `_SRS` or namespace/resource changes
invalidate it; discard the roots and enumerate again. No reconfiguration API
is introduced here. Architecture admission must retain/establish stable
configuration before using any future DMA domain.

`dma::evaluate` and its public numeric `PendingDomain` remain unchanged, with
all three pending obligations intact. Neither public booleans nor fabricated
numeric input can manufacture `NamespaceDma` or clear obligations. A future
admission path must consume authentic namespace evidence alongside platform
memory-path/cache-policy proof and owned mapping. No `DmaAddr`, DMA mapping,
bus-master enablement, generic ISA assumption or QEMU exception is added.

Verification used only isolated Spark3 directory
`/home/crab/Projects/AluminOS-runs/namespace-dma.dBBqMUWg`,
nightly-2026-10-26, `CARGO_BUILD_JOBS=8`. Red: the standalone C fixture compiled
against the previous runtime and failed the ancestor-zero/child-one `_CCA`
assertion. Green: the same fixture passes, including evaluation-error versus
absence, ignored descendant errors, inherited nonidentity translation, local
API preservation, ancestor-only and entirely absent `_DMA`, scope skipping,
missing `_CRS`, reserved `_CCA`, incomplete coverage, input/output overlap,
non-memory ranges, endpoint overflow and depth exhaustion. The fixture stubs
the uACPI namespace/evaluation boundary and exercises production extraction,
resource normalization and composition; it does not execute AML or claim
hardware acceptance. The production path uses real pinned uACPI calls.

Reproduce that focused fixture from the checkout root:

```sh
clang -std=c11 -Wall -Wextra -Werror -O1 -ffunction-sections -fdata-sections \
  -DEXPECT_NAMESPACE_EVIDENCE -I firmware/acpi/vendor/uacpi/include \
  firmware/acpi/tests/namespace_dma.c -Wl,--gc-sections -o namespace-test
./namespace-test
```

Also passed: `cargo test -p aluminos-acpi --lib pci::tests` (2 tests),
`cargo test -p aluminos-acpi --doc NamespaceDma` (1 constructor-forgery
compile-fail test), and `cargo check -p aluminos-acpi --lib --target` for both
`aarch64-unknown-none` and `x86_64-unknown-none`. No prior DMA suite rerun,
local build/test, Spark1 use, guest/QEMU execution, commit or agent delegation.

Stable API accounting: `pci.rs` retains all 15 prior public functions and adds
6, total **21**; **1** new public type with private fields. No new public
fields, unsafe functions or FFI entry points. Source-policy unsafe keyword
count (comments/literals masked) remains **6** in `src/pci.rs` (delta **0**).
Preserved `src/dma.rs` and `tests/dma.rs` remain **0** each. No policy file is
edited by this addition.

## Parent real namespace proof, 2026-10-26

Focused display guests pass with the authentic namespace extractor and modern
keyboard/tablet configuration. Host suites include the standalone production C
fixture through `scripts/test-dma-namespace.py` and the exported DMA evidence
crate tests. Prior PCI-only serial was rejected by the added namespace marker
check before these runs. No domain admission or DMA operation is claimed.

- Spark3 `namespace.ANxDYOZx/target/xtask/logs/run-1793036173258485491-1279953/aarch64-display-1793036184841523531-1279953`: roots=1, examined nodes=3, _DMA definitions=0, explicitly coherent roots=1.
- Spark2 `namespace.8HQULPR3/target/xtask/logs/run-1793036176703347460-900967/x86_64-display-1793036189287233399-900967`: roots=1, examined nodes=3, _DMA definitions=0, explicitly coherent roots=0 (absence, not a noncoherence finding).

Both aggregate processes exit zero. Cases retain source/image/firmware/QEMU
identities and actual screenshots under the runner's AluminOS-runs directory,
mirrored locally under target/remote-evidence. Snapshot base is 9f0b575 plus
the stated input/namespace files; unfinished PCI-device and native DMA modules
are excluded. Later `Interpreter::has_table` and `DmaAddr` producer additions
are not covered by these guest runs. Independent acceptance review remains
pending with the forthcoming device/DMA integration.
