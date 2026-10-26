# ADR-0006: Owned 4 KiB boot-memory takeover

Status: ACCEPTED for owned bootstrap memory on both targets; see
`audits/2026-10-26-memory-filesystem-acceptance.md`. This is not runtime/M1 acceptance.

Replace the inherited address space before adding an allocator, another driver,
or SMP. Use a bounded, heap-free page-table builder shared by both targets;
architectural entry encodings, register state and activation belong only in
`arch/aarch64` and `arch/x86_64`. Both backends implement the common memory
attribute and permission interface before kernel consumers depend on it.

Distinct physical, virtual and DMA address types prevent implicit address-domain
conversions. DMA has no producer until a mapper exists. A non-cloneable boot-memory
owner acquires a page-aligned static arena once; inactive tables are verified
before activation consumes them. Static backing is not a license for unrestricted
global mutable scratch. Retained firmware storage and the exclusive UART mapping
must have explicit owners as well before BOOT-STATIC can be removed.

Construct an explicit bounded mapping manifest from classified Limine intervals,
page-aligned kernel section symbols, retained stack/bootloader/ACPI storage and
the validated UART resource. Do not map physical holes or ordinary Reserved/Bad
ranges as RAM. All final leaves are 4 KiB. Text is RX, read-only data is RO/NX,
data and stacks RW/NX. Kernel text must have no writable HHDM alias; physical
aliases must also agree on cache attributes. Capacity exhaustion, conflicting
ranges, unsupported geometry and permission/attribute conflicts fail closed.

The x86 backend requires four-level paging, NX/PAT, WP and a validated initial
PCID/global-page state before CR3 replacement. The ARM backend preserves valid
48-bit two-half geometry and MAIR entries, then replaces both roots using an
independently reviewed lower-half transition and break-before-make sequence.
It must not access high-half code, stack or literals while TTBR1 is broken.
Transition mappings and temporary roots must be absent from the final active set.

Tradeoff: bounded static table storage and retained bootloader memory cost RAM
and explicitly limit supported boot configurations. They avoid inventing a heap
or reclamation policy before ownership exists. Do not silently trim the manifest
to fit the arena. Reclamation and runtime mapping changes are later work.

Acceptance requires host tests for address/permission/alias/capacity boundaries
using both production encoders, plus guest walks from actual CR3 or both TTBRs.
Every reachable table page must be allocated owned arena storage, and every
leaf must match the manifest;
no block/huge leaves, inherited roots or extra mappings may remain. Then exercise
stack, ACPI and serial after takeover on ARM/KVM and x86/TCG, including negative
arena/table cases. Linker alignment or checking one device leaf is insufficient.
BOOT-4K and BOOT-STATIC remain in the ledger until their respective fixes and
both-target evidence exist. This design does not resolve BOOT-ABORT or BOOT-UNSAFE.

## Finite boundary-remediation scope

Following the [design review](../audits/2026-10-26-memory-design.md), this tranche
repairs the M0 bootstrap boundary only: address types, manifest, bounded builder,
both encoders, replacement of existing mappings, permanent firmware/table owners,
exclusive UART claims and their tests. No allocator, additional driver, SMP,
runtime mapping consumer or component runtime enters this tranche. The stage
stays M0 and all four M1 expiry gates remain unchanged. Historical M0 acceptance
at `335b9d5` does not accept subsequent work. Before broader M1 implementation,
advance the stage; remaining expired hacks must keep the aggregate gate red.

The returning takeover retains the entire validated bootloader RAM reservations,
including the live stack and response pointer graph at their original virtual
addresses. It does not infer stack bounds from a sampled SP. Retain all uACPI
backing pages, metadata and region storage permanently at their original HHDM
addresses; references must remain bound to that one-shot permanent owner.
Unused modules and framebuffer mappings are omitted. Kernel section boundaries
include padding; classified ranges must cover whole pages without rounding into
holes. Split retained image aliases to preserve read-only data and physical W^X.

The generic builder owns four-level 512-entry topology, bounded indexed storage,
manifest validation and semantic whole-tree inspection. Backends own descriptor
bits, canonical regions, physical-width checks and validated control state.
Generic verified tables alone do not authorize hardware activation: the trusted
architecture layer must prove storage physical identity and permanent ownership.
No safe constructor accepting arbitrary slices plus a physical base may activate
hardware. Hardware-updated table entries require explicit trusted access rather
than ordinary immutable Rust references.

The initial x86 contract rejects LA57, PCIDE and PGE; requires long mode/PAE,
NX/PAT, NXE and WP; preserves validated PAT/MTRR meanings. ARM accepts only the
reviewed EL1, 4 KiB, two 48-bit halves and supported PA width/TCR/SCTLR/MAIR state.
Activation acceptance requires an instruction-level review of the lower-half
trampoline, private transition resources and fault vectors, publication barriers,
both root break-before-make sequences, global invalidation and return path.
These contracts remain implementation conditions, not claims of tested support.

The finite register experiment captures inherited state before the existing
console mapper modifies it, then reports through that console. Its new trusted
read-only boundary is one ARM register-read asm block and three x86 unsafe
sites (control-register reads, CPUID intrinsic, feature-gated known-MSR reads).
These exact ceilings are pending independent implementation review; they do not
extend a shortcut or establish a supported activation state. Truncated MTRR
reports must never be used as proof of a complete effective-cache map. The SP
sample is explicitly not a stack extent or the original entry SP.

The initial x86 cache interpreter is restricted to the reviewed Intel architectural
MTRR model. The harness now pins `Nehalem-v1` on q35/TCG, rather than relying on
QEMU's implicit CPU (which can advertise AMD). This selects an actual emulated
Intel model; it does not override the vendor string of another model. AMD cache
extensions require their own implementation/review before admission. Real CPUID,
control and cache state still must validate at boot; model selection is no proof.
The Linux comparison guest must use this identical CPU setting. The harness
argument regression failed before the explicit CPU option and passed afterward
on spark-3; the first integrated pinned-CPU guest remains the runtime check.

The requested bootstrap stack grows from 64 KiB to 256 KiB for bounded table
preflight/walker metadata and boot manifests. Retain all bootloader RAM including
the complete stack reservation; sampled SP never establishes its full extent.
This memory cost is limited to the finite takeover and is not a runtime allocator
or component stack policy. Guest stack use and actual-root walks remain required.
