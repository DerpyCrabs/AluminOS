# ADR-0006: Owned 4 KiB boot-memory takeover

Status: PROPOSED — design preparation, not implementation or milestone acceptance.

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
Every reachable entry must belong to the owned arena and match the manifest;
no block/huge leaves, inherited roots or extra mappings may remain. Then exercise
stack, ACPI and serial after takeover on ARM/KVM and x86/TCG, including negative
arena/table cases. Linker alignment or checking one device leaf is insufficient.
BOOT-4K and BOOT-STATIC remain in the ledger until their respective fixes and
both-target evidence exist. This design does not resolve BOOT-ABORT or BOOT-UNSAFE.
