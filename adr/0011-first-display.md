# ADR-0011: First retained panels on the boot framebuffer

Status: **ACCEPTED for first retained panels**, 2026-10-26. Both target
framebuffers, matching actual QMP captures and all twenty guest outcomes are
verified in [the final display audit](../audits/2026-10-26-display-final.md).
The design and source investigation below preceded implementation. Interactive
window policy, input and the full desktop/browser goal remain open.

## Decision

Use Limine's already configured linear framebuffer, one retained `Scene`, one
reusable CPU `Frame`, and a small exclusive presentation adapter. Draw an opaque
desktop and two overlapping decorated rectangle panels. No GPU driver, PCI
enumeration, mode-setting, font/input/window-manager work or new discovery path
is necessary for these first panels. ACPI/uACPI remains the hardware-discovery
path; framebuffer metadata is a legitimate boot-protocol resource, not a fixed
address or device-tree fallback. This is not the Ladybird desktop acceptance demo.

Runtime wiring follows acceptance of the component recovery gate in
[ADR-0010](0010-retained-scene.md) and [ADR-0009](0009-component-unwind.md).
That work is owned separately; this design neither edits its files nor retires
BOOT-ABORT. No memory-policy waiver is proposed.

## Existing interfaces and smallest integration

- `kernel/src/main.rs` requests Limine revision 6, HHDM, memory map and executable
  identity, but no framebuffer. Its map adapter labels `MEMMAP_FRAMEBUFFER`
  `RegionKind::Reserved`. `kernel/src/boot_memory.rs::prepare` builds a bounded
  `BootManifest = Manifest<512>`; `kernel/memory/src/boot.rs::boot_manifest`
  deliberately omits reserved ranges. Keep that default omission; append only
  the selected, validated framebuffer mapping, not all framebuffer reservations.
- `kernel/memory/src/manifest.rs` already has `MemoryKind::BootFramebuffer`,
  `Mapping::new`, and physical alias/W^X checks. Both `arch/*/paging.rs` encoders
  currently reject that kind. Both encode **and decode** must support it so the
  existing whole-tree verification proves the new leaves after activation.
- Both `arch/*/memory.rs::takeover(manifest, image, port)` return a retained
  noncloneable `Active` with actual-root inspection. Extend this boundary with
  an optional validated boot-display resource and a one-shot display claim
  after successful takeover. The current signature has no display authority.
  ARM owns both TTBR roots; the framebuffer belongs in its final high-half root,
  not in the temporary transition root. x86 owns one CR3 root. Do not duplicate
  the framebuffer into both ARM halves.
- `ui/scene/src/lib.rs` already provides `Scene::{insert,update,remove}`,
  `Renderer::render(&Scene, &mut Frame)`, `CpuRenderer`, and
  `Frame::new(width, height, stride)` plus `bytes/width/height/stride/format`.
  Pixels are premultiplied RGBA8. Keep this crate safe and device-independent;
  no renderer rewrite or second staging buffer is needed.

Add the framebuffer request beside the existing requests in `main.rs`. A new
`kernel/src/boot_display.rs` should copy and validate scalar metadata before
takeover, retaining no EDID/mode-list references. Select the first supported
framebuffer deterministically. Require nonzero dimensions, RGB memory model,
32 bpp, three disjoint 8-bit channel masks within 32 bits, 4-byte-aligned base
and pitch, and `pitch >= width * 4`; check all arithmetic and conversions.
Unsupported metadata or absent response fails this display case explicitly.

Translate the response's HHDM virtual address with checked subtraction, then
prove the complete page envelope of `pitch * height` lies in authentic Limine
`MEMMAP_FRAMEBUFFER` coverage. Page rounding must not extend into a hole or a
different reservation. Reject overlap with retained RAM/image/firmware/UART;
never relabel normal RAM or a generic reserved hole to make it fit. Preserve
the original HHDM VA and PA identity, insert RW/NX `BootFramebuffer` 4 KiB leaves,
and leave unused framebuffer reservations unmapped. Descriptor storage remains
in the already retained bootloader graph. Numerical validation alone grants no
write authority.

Expose proposed `DisplayInfo` (width, height, pitch, masks and effective cache
policy) and `BootDisplay::present(&mut self, &Frame) -> Result<…>` through a
small safe presentation interface. The private, noncloneable handle is minted
only once by the architecture's active owner, borrows that owner, and cannot
outlive its mapping. No safe raw-address constructor, mutable framebuffer slice,
or public claim from copied metadata. Put raw volatile pixel writes and completion
barriers in new `arch/aarch64/display.rs` and `arch/x86_64/display.rs`; keep pure
format conversion/shared interface in `kernel/src/boot_display.rs`. Architecture
modules expose matching interfaces through the existing build-selected `arch`;
no generic architecture cfg. Board-specific behavior stays in `board/`.

Present row by row using the destination pitch and reported mask shifts, never
an RGBA memcpy assumption. Use aligned volatile 32-bit stores, no reads from
scanout and no writes to padding. The opaque background makes every visible
source pixel opaque; otherwise explicitly composite premultiplied pixels over
black. No alpha unpremultiplication is needed. Complete publication before the
serial presentation marker (ARM WB cache clean plus completion barrier, x86
store fence, implemented/reviewed in their architecture modules). This provides
completed CPU writes, not vblank synchronization or tear-free presentation.

## Cache decision: preserve validated boot meanings

Do not map scanout as `Normal`, assume WB, or program PAT/MTRRs/MAIR to force a
boot to pass. Preserve the boot framebuffer attribute and reject unsupported
state. Pinned Limine **12.9.4**, protocol revision 6 and Rust binding **0.6.5**
contracts are source-verified in the addendum below. Existing diagnostics are
**not** evidence of display-enabled state.

- ARM: extend `arch/aarch64/paging.rs::{Snapshot,Format}` with a distinct
  framebuffer slot: the loader uses slot 1, with a firmware-derived attribute.
  For this RAMFB path accept validated Normal-WB (`0xff`, requiring cache clean
  on presentation) or Normal-NC (`0x44`). Retain normal slot 0 (`0xff`) and UART
  slot 2 (`0x00`). The current
  `arch/aarch64/memory.rs::format` checks only slots 0/2; it must validate the new
  slot when display is requested, preserve TCR/SCTLR/MAIR and the supported
  shareability contract, and emit/decode NX leaves with that distinct slot.
  Do not reuse UART Device encoding for framebuffer RAM. The old no-display
  audit records MAIR `0xff`; slot 1 then being zero proves nothing about a boot
  with an actual graphics device. A different enabled state is a bounded blocker,
  not permission to rewrite the inherited slot.
- x86: `arch/x86_64/memory.rs::prepare` currently rejects every non-Normal
  mapping, and `transition::{validate,activate}` proves WB only. Partition normal
  and framebuffer coverage; continue the exact WB proof for all normal leaves
  and all arena pages. Add explicit borrowed framebuffer coverage to `Validated`
  and recheck it before and after activation. Use framebuffer PAT slot 5: the
  pinned loader installs `0x0000010500070406` and selects that slot. Still check
  actual PAT, never assuming a slot by number alone.
  Extend `cache.rs`'s existing bounded MTRR interval traversal to resolve the
  framebuffer range separately: resolve MTRR overlaps first, then combine the
  resulting supported UC/WC/WT/WP/WB type with PAT WC to obtain effective WC.
  Reject undefined MTRR overlaps and unsupported state. RAM's WB predicate stays
  unchanged. Validate complete MTRRs, all range boundaries, width and alias
  compatibility; WC advertised in PAT alone is insufficient. Record the proven
  effective WC type without a performance claim. Keep the Intel
  model and all existing control-register restrictions. Update the activation
  safety contract, which currently explicitly excludes device leaves.

The framebuffer slot must decode back to `BootFramebuffer`, distinct from the
normal and UART slots. Preserve compatible attributes across inherited and
owned surviving mappings; do not touch framebuffer bytes before the validated
switch. Existing manifest checks still reject differing cache kinds on physical
aliases. Keep the 512-page owned table arena and 512-entry manifest initially;
let the builder preflight fail on genuine exhaustion, never trim coverage or
introduce huge pages. Typical extra leaf-table storage is small, but only the
actual built manifest establishes capacity.

## Heap and retained demonstration

`kernel/src/heap.rs::ARENA_BYTES` is 8 MiB; `Frame::new(1024,768,4096)` needs
3,145,728 bytes (3 MiB), leaving 5 MiB nominally for the small scene and other
allocations. **Do not enlarge the heap for this first mode.** Request 1024×768×32
with entry-local `resolution: 1024x768x32` in the generated Limine configuration
(`xtask/src/main.rs`); require the returned mode for the deterministic case.
Use tight CPU stride `width * 4`, independent of scanout pitch. Do not silently
accept 4K, allocate two frames, or assume total free bytes imply a contiguous
allocation. Handle `Frame::new` failure; report current `HEAP.used_bytes()` from
the integrating owner's allocator interface. If larger modes later become a
requirement, size the arena from that requirement in a separate change.

Add the `aluminos-scene` dependency to `kernel/Cargo.toml` and its allowlist in
`arch/layers.toml`. A small system-owned display demo creates the background,
two panel groups and title bars, renders, presents, then updates one retained
panel using the same `NodeId` and `Frame` and presents again. No app receives
unrestricted `&mut Scene`. Coordinate the call site after heap initialization
and the accepted recovery work with its owner; do not modify that work in this
design task. Register new files and exact independently reviewed unsafe ceilings
in `unsafe_budget.toml`; no blanket budget increase or ledger expiry change.

## QEMU and host-visible acceptance plan

`xtask/src/lib.rs::qemu_args` currently uses `-display none`, with no explicit
ARM graphics device. Keep headless display output and all current CPU, firmware,
single-CPU, memory, ACPI and accelerator settings. For a dedicated display case:

- ARM: retain `virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off`,
  `-accel kvm -cpu host`; add `-device ramfb`. AAVMF configures the RAM framebuffer
  before Limine. Guest code uses only the Limine response, never fw_cfg directly.
- x86: retain `pc-q35-8.2,acpi=on`, `-accel tcg -cpu Nehalem-v1`; explicitly select
  `-vga std` for OVMF's linear framebuffer. Do not add a second graphics device.
  Keep SPCR injection and the board debug-exit path for existing test cases.

Installed firmware driver availability and source support for 1024×768 are
established below. Actual GOP initialization and the returned mode still require
guest verification. If absent, that specific runtime contract is the blocker;
do not start a virtio-GPU command driver or invent an address.
`-display none` hides the host window; it does not replace a scanout device.

`xtask/src/qmp.rs::run_qmp` already owns the QMP socket, deadline and lifecycle,
but its `Protocol` accepts only capabilities/start responses. Extend that single
pump for explicit screenshot command IDs and bounded readiness checks; a second
QMP client is unnecessary. `xtask/snapshot.py` freezes build sources, **not**
display screenshots. Save QMP `screendump` PPMs beside serial/QMP logs and source,
kernel, firmware and command provenance in `xtask/src/main.rs::boot` evidence.

The display case must not take the existing immediate `board::exit` path before
capture. After the retained update, final present and completion barrier, emit a
unique serial marker with dimensions/pitch/masks/cache type and remain halted
with interrupts masked. Capture the final state only: no new input or guest/host
handshake is needed, and no two-state on-screen transition evidence is claimed.
The host retains its deadline. Host QMP `quit` after successful capture is a
display-case cleanup outcome, **not** guest shutdown success; do not weaken the
existing test lifecycle classifier to accept it.

Inspect each target's rendered image and check dimensions plus independently specified
RGB samples for background, each panel, overlap, clipping and changed region.
Poll `screendump` within the existing deadline until scanout reflects the marker;
serial success or a RAM-buffer hash alone cannot pass. Require post-switch actual
CR3/TTBR whole-tree evidence including framebuffer 4 KiB RW/NX leaves, unchanged
RAM W^X/cache proofs, and working serial/ACPI rereads. Focused encoder/cache/format
checks and both guest screenshots are later implementation evidence, not work
performed by this ADR. No claim of input, movable windows, runtime recovery,
performance or complete desktop follows from these panels.

## Pinned-source and installed-firmware resolution (2026-10-26)

Research only: network source reads and read-only inspection on Spark3; no
build, test, VM, package install or firmware write. The decisions below settle
the earlier source questions, not runtime acceptance.

**Loader and binding.** GitHub's `v12.9.4` annotated tag resolves through
`1e512b2b71845073f2d0c923157baf29368175aa` to commit
`8ad14430bc9f2c24679cda558981ef53e6e3b18c`. References here use that commit.
Spark3's cached `limine-0.6.5.crate` SHA-256 is
`29363c0f37e66e18575fadf7141c56ee7ea04ae5fecbeb25eff303f77af203a9`;
its VCS metadata identifies `robotman2412/limine-boot-rust` commit
`24bb17bb19d0e1d8e14b3a8d624c4af69cde6adf`.

- The exact Rust API is `FramebufferRequest::new()` (request revision **0**),
  `.response()` and `response.framebuffers() -> &[&Framebuffer]`.
  `Framebuffer::address() -> *mut ()`; dimensions/pitch are public `u64`, bpp
  `u16`, masks/model `u8`; `FRAMEBUFFER_RGB == 1`. Use these scalar fields and
  checked size arithmetic. Do **not** use `size()` (unchecked multiplication),
  `as_slice()`, `as_slice_mut()`, EDID or revision-1 mode lists. Request revision
  0 is independent of base revision 6 and sufficient for the selected GOP mode.
  Sources: [request.rs](https://github.com/robotman2412/limine-boot-rust/blob/24bb17bb19d0e1d8e14b3a8d624c4af69cde6adf/src/request.rs#L194-L238),
  [framebuffer.rs](https://github.com/robotman2412/limine-boot-rust/blob/24bb17bb19d0e1d8e14b3a8d624c4af69cde6adf/src/framebuffer.rs#L24-L63).
- Loader `reported_addr` adds `direct_map_offset`; the framebuffer response uses
  it for the physical framebuffer base. Therefore checked subtraction of the
  reported HHDM offset is correct. `build_pagemap` remaps framebuffer HHDM ranges
  using `VMM_FLAG_FB`. The loader registers `pitch * height` as framebuffer
  memory and handles page-edge conflicts. Our stricter complete-page coverage
  remains required: do not assume every arbitrary mode's reservation is aligned.
  The selected 4096-byte pitch × 768 rows and page-allocated RAMFB satisfy the
  intended geometry; actual metadata is still checked.
  [limine.c: mapping, registration and response](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/protos/limine.c).
- The entry-local spelling is exactly `resolution: 1024x768x32`. It is a
  preference: Limine may fall back, so the demo must validate the returned mode.
  `interface_resolution` only controls the loader UI.
  [CONFIG.md](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/CONFIG.md#L305-L316).

**Cache correction.** ARM slot **1**, not its value, is fixed. Before handoff,
Limine translates each framebuffer under the firmware tables with `AT S1E1W`
or `S1E2W`, takes `PAR_EL1[63:56]`, combines multiple displays conservatively,
and writes the result into MAIR byte 1. One WB framebuffer can yield `0xff`;
Normal-NC `0x44` is not universal. No framebuffer yields zero. This happens
from discovered graphics resources, not simply from presence of the request.
The framebuffer PTE selects AttrIndx 1 and Inner Shareable in the supported
non-DS geometry. Preserve those meanings in owned tables.
[attribute selection](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/protos/limine.c#L1801-L1852),
[PTE encoding](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/mm/vmm.c#L195-L207).

The firmware RAMFB driver allocates reserved pages from system RAM without a
cache-attribute change; ArmVirt maps system RAM WB. Thus **WB is the expected
single-RAMFB path**, an inference from the sources, subject to live validation.
Keep `MemoryKind::BootFramebuffer` even when its attribute equals Normal WB:
it is a different owned resource and descriptor slot. After pixel stores,
clean framebuffer cache lines to PoC using `DC CVAC` and finish with `DSB SY`
before the marker. Derive line size from `CTR_EL0.DminLine` (`4 << field`), check
rounding stays within the owned page envelope, and include nontrapping cache
maintenance in the architecture contract. For validated NC, a completion
barrier suffices. Do not substitute a barrier for WB cache cleaning. Limine's
own ARM framebuffer flush uses this same PoC clean operation.
[RAMFB allocation](https://github.com/tianocore/edk2/blob/edk2-stable202402/OvmfPkg/QemuRamfbDxe/QemuRamfb.c#L298-L314),
[ArmVirt RAM mapping](https://github.com/tianocore/edk2/blob/edk2-stable202402/ArmVirtPkg/Library/QemuVirtMemInfoLib/QemuVirtMemInfoLib.c#L90-L94),
[loader flush](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/lib/fb.c#L126-L130),
[cache-clean implementation](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/sys/cpu.h#L292-L317).

x86's handoff explicitly writes PAT `0x0000010500070406`. Framebuffer flags
select PWT=1, PCD=0, PAT=1, hence slot **5**; for a 4 KiB leaf PAT is bit **7**,
not the large-page bit 12. The earlier slot choice is confirmed, not replaced.
Effective WC must still be proven from actual MTRRs as specified above;
preserve cache controls and use `SFENCE` after stores. Loader temporary firmware
WC setup/restoration is not authority for a kernel PAT/MTRR rewrite.
[handoff PAT](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/protos/limine_32.asm_x86#L14-L23),
[framebuffer flags](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/mm/vmm.h#L9-L11),
[4 KiB PAT placement](https://github.com/Limine-Bootloader/Limine/blob/8ad14430bc9f2c24679cda558981ef53e6e3b18c/common/mm/vmm.c#L168-L174).

Correction to the initial proposal: **MTRR UC plus PAT WC is WC, not UC**, on
the supported Intel model. Intel SDM volume 3A, table 13-7 specifies PAT WC
yielding WC for each supported resolved MTRR type. UC dominance still matters
while resolving overlapping MTRRs; it is not the subsequent PAT-combination
rule. Keep malformed/undefined overlap rejection and the existing strict RAM
WB checks; do not report a fictitious UC framebuffer fallback.
[Intel SDM, revision 089, table 13-7](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf).

**Installed firmware evidence.** On Spark3, both packages are
`2024.02-2ubuntu0.10`. All four installed files exactly match
`xtask/dependencies.txt` SHA-256 pins:

| File under `/usr/share` | SHA-256 |
| --- | --- |
| `AAVMF/AAVMF_CODE.fd` | `545e2eda871a00dba51c0df48a34829fe3b0de6ec10ea760c75f1fc1c6a29dc5` |
| `AAVMF/AAVMF_VARS.fd` | `b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f` |
| `OVMF/OVMF_CODE_4M.fd` | `ad23261d43116abc3747d59a7837fbf578c9586a8993f4eeba064cd07eccb083` |
| `OVMF/OVMF_VARS_4M.fd` | `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e` |

Read-only, in-memory LZMA decompression of AAVMF's guided section payload at
file offset `0x2a168` produced 6,896,656 bytes and found the DXE FFS header for
`QemuRamfbDxe` GUID `dce1b094-7dc6-45d0-9fdd-d7fc3cc3e4ef` at decompressed
offset `0x62b558`. OVMF's payload at `0xa8` produced 16,122,000 bytes and found
`QemuVideoDxe` GUID `e3752948-b9a1-4770-90c4-df41c38986be` at `0x4ec940`.
These are installed-driver presence evidence, not executed-driver evidence.
Both package `README.Debian` files identify these CODE images and empty VARS
templates for non-Secure-Boot use; continue using a fresh writable VARS copy.

The matching [Ubuntu packaging source](https://archive.ubuntu.com/ubuntu/pool/main/e/edk2/edk2_2024.02-2ubuntu0.10.debian.tar.xz)
(SHA-256 `590bbf0244e81e689ce325304c45fe20ac2d5ad9682470e3bc84352e2b1970fd`)
builds `ArmVirtQemu.dsc` and `OvmfPkgX64.dsc`; its patch set has no references
changing QemuRamfb, QemuVideo or QemuVirtMemInfoLib. Upstream release sources
and the installed matching driver GUIDs establish these narrow contracts:

- AAVMF includes [QemuRamfbDxe](https://github.com/tianocore/edk2/blob/edk2-stable202402/ArmVirtPkg/ArmVirtQemuFvMain.fdf.inc#L163-L168).
  Its driver locates `etc/ramfb`, publishes GOP, offers 1024×768, uses
  XRGB8888 / `PixelBlueGreenRedReserved8BitPerColor`, and configures width×4
  stride. Firmware performs fw_cfg setup; AluminOS does not discover through
  fw_cfg or DT. [Driver](https://github.com/tianocore/edk2/blob/edk2-stable202402/OvmfPkg/QemuRamfbDxe/QemuRamfb.c).
  QEMU 8.2.2's standalone [RAMFB device](https://github.com/qemu/qemu/blob/v8.2.2/hw/display/ramfb-standalone.c)
  owns a graphics console and exposes its update callback. Keep `-device ramfb`.
- OVMF includes [QemuVideoDxe](https://github.com/tianocore/edk2/blob/edk2-stable202402/OvmfPkg/OvmfPkgX64.fdf#L356-L358).
  It recognizes standard VGA PCI `1234:1111` and enables the Bochs linear
  framebuffer; its Bochs mode list includes 1024×768.
  [Detection](https://github.com/tianocore/edk2/blob/edk2-stable202402/OvmfPkg/QemuVideoDxe/Driver.c#L43-L47),
  [modes](https://github.com/tianocore/edk2/blob/edk2-stable202402/OvmfPkg/QemuVideoDxe/Initialize.c#L200-L220).
  QEMU's [standard VGA specification](https://github.com/qemu/qemu/blob/v8.2.2/docs/specs/standard-vga.rst)
  confirms that PCI identity and a default 16 MiB framebuffer BAR. Keep
  `-vga std`; guest code neither probes the BAR nor programs Bochs registers.

**Settled minimal API.** `boot_display::from_limine(response, hhdm, memory_map)`
returns checked scalar geometry plus VA/PA/page extent, not a writer. Both
architecture `takeover` functions accept `Option<ValidatedBootDisplay>` and
verify its exact manifest coverage and their cache contract. A retained
`Active::claim_display(&mut self) -> Result<BootDisplay<'_>, …>` consumes an
internal one-shot flag. `BootDisplay::{info,present}` lends no raw pointer or
slice. Its private backend stores ARM WB/NC publication policy or x86 effective
WC policy; `DisplayInfo` reports semantic cache/presentation capabilities,
not register values as caller-settable authority. `present` checks matching
dimensions and RGBA8 format, converts masks, writes, and completes the selected
publication operation. Reject other ARM MAIR values for this first RAMFB path;
do not implement speculative Device/WC/WT handling. No heap expansion, new
renderer abstraction, mode-setting API or GPU transport is needed.

The loader/binding/device source questions are resolved. Remaining gates are
component acceptance, implementation safety review (especially WB cache clean
and effective x86 MTRRs), and the planned actual-root plus QMP screenshot
evidence on both guests. No guest success is implied by this research.
