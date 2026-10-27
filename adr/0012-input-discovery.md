# ADR-0012: Shortest real keyboard/pointer path

Status: **PROPOSED; prerequisite conflict identified**, 2026-10-26. Design only.
Baseline: owned 4 KiB/heap/RAM-FS/unwind accepted at `16708a4`; retained panels
and both screenshots reported achieved, full matrix still running. This ADR
does not accept that matrix. Only this file is owned by this task.

## Decision and immediate blocker

Use modern PCI virtio keyboard plus absolute tablet on **both** ARM virt/KVM
and x86 q35/TCG. Host keys/pointer must traverse the emulated device, guest DMA
queue, native input policy, retained scene and existing framebuffer presenter.
No serial-fed actions, host-written native events, PS/2/USB diversion, DT,
fixed hardware addresses or discovery-probe fallback; no UEFI services after
Limine. QEMU configuration belongs in host tooling and QEMU assumptions in
`board/`, never shared firmware/drivers.

**The exact requested prerequisites cannot all run on the pinned platform.**
QEMU **v8.2.2** explicitly lists `CPUID_EXT_TSC_DEADLINE_TIMER` as missing from
TCG; the current `Nehalem-v1` also lacks it. Changing CPU model or adding
`+tsc-deadline` does not implement the missing TCG facility. Therefore a genuine
generic-timer/TSC-deadline pair before consumers is a hard blocker, not optional
hardening. Resolving it requires an explicit platform/implementation or timer
requirement change; none is authorized here. Do not silently substitute LAPIC
countdown, HPET or a software deadline and claim the requested backend works.
[Pinned CPU feature masks and Nehalem definition](https://github.com/qemu/qemu/blob/v8.2.2/target/i386/cpu.c#L639-L650).

Polling is legal for virtio, but **does not bypass this project's prerequisites**:
the pinned uACPI `uacpi_namespace_load()` calls `uacpi_initialize_events()`,
which installs the FADT SCI handler on non-reduced-hardware q35. This is an
interrupt-interface consumer before input exists. `NO_ACPI_MODE` does not skip
that call. Its clock, Stall/Sleep and synchronization callbacks also need real
semantics. Barebones cannot evaluate AML. Compiling reduced-hardware stubs for
q35, returning success from a dummy SCI installer, or extracting a familiar AML
byte pattern would disguise missing support. Choose full uACPI after both
interrupt and timer backends; a separate interpreter-only uACPI fork is not
the shortest accepted path. See pinned
[uacpi.c](../firmware/acpi/vendor/uacpi/source/uacpi.c),
[event.c](../firmware/acpi/vendor/uacpi/source/event.c) and
[kernel_api.h](../firmware/acpi/vendor/uacpi/include/uacpi/kernel_api.h).

## Dependency order after resolving the timer conflict

1. **Owned mappings and DMA foundation, both architectures.** Closest working
   example is `Active::claim_display()` in `arch/*/memory.rs` plus
   `arch/*/display.rs`, not the inherited UART mapper. Current takeover owns a
   fixed manifest; add bounded post-takeover device mapping with permanent
   table-page ownership, 4 KiB RW/NX leaves, alias checks, cache validation and
   architecture TLB publication. Required for ECAM, controller/BAR registers and
   AML OperationRegions discovered later. Never map all Reserved memory.
   Add a one-shot page-aligned DMA arena with verified physical backing (a
   reserved image arena suffices initially); ordinary heap VA is not DMA proof.

2. **Controllers and time before uACPI clients.** From early ACPI tables obtain
   MADT, GTDT, IORT and FADT resources. ARM needs GICv3 distributor/redistributor,
   CPU interface, owned LPI property/pending tables and ITS command/device/
   collection tables; follow IORT PCI requester-ID mappings to the ITS identifier
   and MADT ITS base, never assume DeviceID equals BDF. x86 needs permanent IDT,
   LAPIC and MSI-X delivery; **also IOAPIC/GSI routing for q35 SCI**, using MADT
   overrides and FADT trigger/polarity rules. SCI is not an MSI-X source.
   Establish bounded handlers/deferred work, acknowledgement and masking on both
   backends before enabling callers. ARM generic timer uses GTDT interrupt and
   architectural counter frequency; x86 deadline requires actual capability and
   a proven frequency/time conversion, not a guessed TSC rate. Controller tests
   may exercise each backend internally before publishing the shared interface.
   [QEMU IORT construction](https://github.com/qemu/qemu/blob/v8.2.2/hw/arm/virt-acpi-build.c#L305-L466).

3. **Full uACPI → PCI roots → ECAM → translated BARs.** Change
   `firmware/acpi/{build.rs,bridge.c,src/lib.rs}` and its lifetime contract:
   compile the pinned interpreter/resources implementation, supply owned heap,
   mappings, PCI/I/O, monotonic time, locks, waits, IRQ and work callbacks. Retain
   the current early-table owner and ACPI RAM through the supported early-access
   transition; do not reinitialize its C globals or invalidate borrowed tables.
   Namespace load/init must succeed; then resolve present PNP0A08/PNP0A03 roots,
   `_SEG`, `_BBN`, bus ranges and `_CRS`. Match validated MCFG allocations to
   these roots. ECAM address is `base + (bus << 20) + (device << 15) +
   (function << 12) + offset`: MCFG base is bus-zero-relative, even with a
   nonzero start bus. Check segment/range/alignment/overflow and configuration
   access widths; MCFG supplies configuration space, **not BAR translation**.

   Enumerate only ACPI-authorized buses. Accept firmware-assigned memory BARs;
   size discovered BARs with decode/bus mastering disabled and restore them,
   including paired 64-bit BARs. This standard sizing is not an address-probe
   fallback. Require complete BAR and capability extents inside root/bridge
   windows. Translate PCI bus addresses through `_CRS` address descriptors
   (`CPU = bus + translation offset` for the accepted positive windows), with
   overflow/overlap checks. Reject unsupported translations, unassigned BARs or
   unsupported bridges explicitly; initial fixture uses direct root devices.
   QEMU's generators currently describe memory windows with zero offset; that
   is source corroboration, never a guest identity-address assumption.
   [ACPI 6.5 §§6.2, 6.4](https://uefi.org/sites/default/files/resources/ACPI_Spec_6_5_Aug29.pdf),
   [ARM root AML](https://github.com/qemu/qemu/blob/v8.2.2/hw/pci-host/gpex-acpi.c#L198-L278),
   [q35 root AML](https://github.com/qemu/qemu/blob/v8.2.2/hw/i386/acpi-build.c#L1550-L1721).

4. **DMA contract → virtio PCI → input → visible interaction.** DMA translation
   is independent of BAR translation: resolve `_DMA`, ARM `_CCA` and IORT,
   and reject unsupported IOMMU domains (including DMAR/VIOT arrangements).
   Only the verified direct/coherent domain may mint `DmaAddr`; absence of a
   guest IOMMU driver is not proof of identity DMA. Each buffer has exclusive
   CPU/device ownership and a retained physical allocation. Both backends must
   implement publication/acquisition and MMIO ordering; ARM DMA barriers are
   not compiler fences. Coherent DMA still requires ordering. Noncoherent DMA
   may fail explicitly initially; it cannot silently omit cache maintenance.
   No Rust references to device-owned mutable bytes; recycle only after checked
   completion, and retain allocations through reset/quiescence, including unwind.

   Discover virtio vendor/device `1af4:1052` and bounded PCI capability chains.
   Validate common/notify/ISR/device regions and notification offsets. Reset,
   ACKNOWLEDGE/DRIVER, negotiate VERSION_1 with a small supported feature set,
   verify FEATURES_OK; use split queues and then DRIVER_OK. Configure eventq
   and statusq; post writable eight-byte event buffers, validate used IDs,
   lengths and wrapping indices, and replenish promptly. Query event bitmaps
   and absolute-axis bounds with select/subsel and stable configuration reads.
   Decode little-endian events, accumulate through SYN_REPORT; clamp tablet
   scaling and clear capture/pressed state on detected loss/reset. Ignore
   unsupported events. Status LEDs and packed queues can wait.
   [Virtio 1.2, §§2.7, 3, 4.1, 5.8](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html).

## Small shared surface and acceptance

Proposed files/API, with matching architecture implementations before consumers:

- `kernel/memory/src/{device,dma}.rs`, `arch/*/{memory,dma}.rs`:
  `map_device(Resource) -> MmioLease`, `allocate_dma(domain, layout) -> DmaBuffer`,
  ownership transfer `publish/acquire`; private constructors, bounded register
  access, no public raw mutable slice or arbitrary PA-to-DMA conversion.
- `kernel/platform/src/{interrupt,time}.rs`, `arch/*/{interrupt,time}.rs`:
  `bind_gsi`, `allocate_msi(RequesterId) -> MsiLease{address,data}`, mask/unmask,
  acknowledge; `now_ns`, `arm_deadline`, `cancel`. MSI-X table programming lives
  in PCI transport; architecture code supplies the routing message/lifetime.
- `firmware/acpi/src/pci.rs`, `drivers/pci/src/lib.rs`,
  `drivers/virtio/src/{pci,split}.rs`, `drivers/input/src/lib.rs`:
  owned `PciRoot/Function/BarLease`, `InputSource::poll(&mut EventBatch)`.
  Architecture-independent native events contain key/button/motion/sync data.
- `kernel/src/desktop.rs`: retain Scene, Frame and panel IDs across iterations;
  add cursor, topmost hit testing, focus and title-bar pointer capture/drag.
  A real key toggles the focused panel's color (release does not retrigger).
  Present only changed scenes. Text/IME, repeat and a general window manager
  are optional later work. Update layer allowlists and reviewed unsafe budgets.

Explicit temporary strategy: after prerequisites, busy-poll bounded queue batches
in the desktop loop; no interrupt API calls from input, no HLT/WFI while waiting
for input. Disable PCI INTx, mask MSI-X, leave virtio vectors NO_VECTOR and set
split-ring notification suppression (which is advisory). This defers input IRQ
wiring only, **not** uACPI's interrupt/time dependencies. Remove the temporary
strategy when both-target MSI-X wake/rearm tests pass; no efficiency claim.

In `xtask/src/{lib,main,qmp}.rs`, add `virtio-keyboard-pci` and
`virtio-tablet-pci` to both fixtures, preserving existing framebuffer devices.
These devices force modern virtio in
[QEMU 8.2.2's PCI binding](https://github.com/qemu/qemu/blob/v8.2.2/hw/virtio/virtio-input-pci.c).
Use a real host display/VNC session for manual interaction; automated QMP
`input-send-event` is acceptable only through QEMU's emulated input backend,
never a native-event substitute. Its
[HID backend](https://github.com/qemu/qemu/blob/v8.2.2/hw/input/virtio-input-hid.c)
routes keys, absolute axes and buttons to virtio events.

Planned checks, **not run here**: `firmware/acpi/tests/pci.rs` for nonzero bus
starts, nonidentity translation and malformed AML/resources;
`kernel/memory/tests/dma.rs` plus `tests/architecture/src/input_tests.rs` for
ownership, cache/alias and both actual-root mappings; transport fixtures for
capability cycles, queue wrap, invalid completion and reset; scene tests for
focus/capture/key release. Then Spark3 ARM/KVM and Spark2 x86/TCG must each show
cursor movement, click focus, title-bar drag/release and keyboard color change
in before/after screenshots, with device completion evidence and no spontaneous
movement during a no-input interval. Keep existing memory/display acceptance.
No Spark1, tests, VM execution, implementation or commits were performed here.

## Addendum: preserve TSC-deadline by completing the host emulator

Research decision, 2026-10-26: **patch the existing QEMU 8.2.2 host pin**, keeping
the OS hardware interface and both-backend requirements unchanged. This
supersedes the earlier unresolved choice of platform versus timer requirement:
the user has selected investigation of a host implementation. Feasible as a
bounded emulator change, but not merely adding a CPUID bit or MSR variable;
acceptance below must precede any claim that the blocker is resolved in code.

**An upgrade alone does not resolve it.** Direct source inspection found the
system-TCG feature still missing in
[10.2.4, `3e0bcba1`](https://github.com/qemu/qemu/blob/3e0bcba1ca7d6607ca49a988d165f052a3a53323/target/i386/cpu.c#L915-L933),
[11.1.2, `4fc49f46`](https://github.com/qemu/qemu/blob/4fc49f46dc95d4a27de2509e7fceb2931e91faeb/target/i386/cpu.c#L896-L914),
and [upstream HEAD inspected, `d7314928`](https://github.com/qemu/qemu/blob/d73149283205645625bfa9fe029cfb68e4c4a9ae/target/i386/cpu.c).
The newer `target/i386/tcg/system/misc_helper.c` still lacks deadline MSR
dispatch and `hw/intc/apic.c` still uses countdown-timer scheduling. The
`CONFIG_USER_ONLY` allowance does **not** implement privileged system emulation.
Targeted issue/patch searches found no reusable implementation; this is not a
claim to have exhaustively audited every fork. Upstream
[issue 2381](https://gitlab.com/qemu-project/qemu/-/issues/2381) independently
identifies the TCG TSC timebase problem; closed
[issue 1534](https://gitlab.com/qemu-project/qemu/-/issues/1534) concerns user-mode
feature warnings, not a working system deadline timer.

### Minimal patch series and exact boundaries

Base commit: **`11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea`** (v8.2.2).
Keep `pc-q35-8.2`, TCG, single vCPU and the Intel `Nehalem-v1` baseline, with
explicitly enabled architectural additions. Proposed patch storage is
`board/qemu-q35/qemu-patches/`; record base SHA, ordered patch hashes, source
archive hash, build configuration/compiler and resulting binary hash in
`xtask/dependencies.txt` and retained run provenance. A patched revision/hash
cannot be supplied before implementation exists. `xtask/src/{lib,main}.rs` and
`scripts/remote.sh` must select that exact binary and reject missing features,
not silently use the distribution binary. Linux benchmark runs use the same
binary hash, machine, accelerator, CPU features/frequency, vCPU count, firmware
and devices. No QEMU detection or emulator-specific timing constants in AluminOS.

1. **One coherent TSC timebase.** In QEMU
   [`hw/i386/x86.c::cpu_get_tsc`](https://github.com/qemu/qemu/blob/v8.2.2/hw/i386/x86.c#L541-L545),
   replace the host-cycle-derived source only for the opt-in patched TCG mode
   with `QEMU_CLOCK_VIRTUAL` at a defined 1 GHz plus a per-vCPU writable epoch.
   Existing [`system/cpu-timers.c`](https://github.com/qemu/qemu/blob/v8.2.2/system/cpu-timers.c#L41-L100)
   distinguishes host ticks from virtual nanoseconds: interpreting the old
   counter as nanoseconds would be wrong. Share one conversion between RDTSC,
   RDTSCP, RDMSR(TSC) and deadline scheduling. Add architectural IA32_TSC
   read/write handling, re-evaluate armed deadlines after writes, and keep the
   writable epoch separate from `env->tsc_offset` used by SVM. In
   `target/i386/{cpu.c,cpu.h}`, advertise truthful CPUID leaf 0x15 ratio/crystal
   data and maximum leaf for this mode (1:1, 1 GHz); do not depend on model-name
   calibration or expose unimplemented leaves/features. `tsc-frequency` alone
   currently does not establish this TCG clock. Initially admit only 1 GHz,
   single-vCPU system TCG, no icount/replay/nested virtualization; reject other
   combinations at realization. Guest HLT advances virtual time; QMP stop does
   not. This is emulated hardware time, not a cycle-accurate performance model.

2. **MSR and APIC behavior together.** Extend
   [`target/i386/tcg/sysemu/misc_helper.c`](https://github.com/qemu/qemu/blob/v8.2.2/target/i386/tcg/sysemu/misc_helper.c)
   `helper_{rdmsr,wrmsr}` for IA32_TSC_DEADLINE (`0x6e0`), using the existing
   `CPUX86State::tsc_deadline` as the single architectural value. Feature-absent
   access must #GP, not fall through the current unknown-MSR zero/ignore path.
   In `hw/intc/{apic,apic_common}.c` and
   `include/hw/i386/{apic,apic_internal}.h`, add deadline-mode dispatch to the
   existing LAPIC timer, register writes and count reads. The contract is LVT
   bits 18:17 = `10`, unsigned TSC comparison, nonzero arm/rearm, zero cancel,
   one event then clear, and disarm on transitions into/out of deadline mode.
   Outside deadline mode the MSR reads zero/writes do nothing. Initial-count
   writes are ignored and current-count reads zero in deadline mode; divider
   settings cannot alter its rate. Retain ordinary APIC mask/enable, IRR,
   priority, EOI and CPU wake semantics; no direct jump to a guest handler.
   [Intel SDM revision 089, Vol. 3A §12.5.4.1](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf)
   is the normative contract, including xAPIC MMIO-to-WRMSR ordering via MFENCE.

3. **Scheduling correctness, then CPUID.** Schedule on `QEMU_CLOCK_VIRTUAL`;
   for a future target convert remaining ticks with overflow-safe arithmetic,
   rounding upward, and recheck unsigned TSC at callback before delivery.
   Handle already-due targets promptly and huge targets without signed overflow
   or a busy callback loop. Distinguish expiry from interrupt acceptance:
   masking suppresses delivery, not the passage of time or a fresh rearm.
   Serialize MSR/LVT updates and callbacks with QEMU's device locking; audit
   TCG WRMSR translation/I/O boundaries in `target/i386/tcg/translate.c` so the
   callback can run and HLT can wake. Cancellation must remove scheduled work
   without retracting an interrupt already accepted by the APIC. Reset/INIT
   clear/cancel consistently. `target/i386/machine.c` already migrates the
   deadline field, but that does not restore the new epoch or rearm the timer:
   add a versioned state/post-load contract, or initially block migration and
   savevm for this opt-in mode explicitly. Only after these paths work add
   `CPUID_EXT_TSC_DEADLINE_TIMER` to system-TCG support and enable
   `tsc-deadline=on` in the pinned CPU fixture, with feature enforcement.
   Preserve old behavior when disabled and leave KVM/HVF paths untouched.

### Finite acceptance, including the clock/clockevent distinction

Planned QEMU tests: add `tests/qtest/tsc-deadline-test.c` and register it in
`tests/qtest/meson.build`; use a small freestanding guest payload under
`tests/tcg/i386/system/` for real CPL0 RDMSR/WRMSR/IDT/HLT execution. Pure qtest
register manipulation is insufficient. Cover: feature-off #GP; advertised
frequency matching TSC progression; deadline readback; future/equal/past targets;
cancel and earlier/later rearm; exactly one interrupt/clear; mask/unmask and
IF/TPR blocking; EOI and second arm; mode transitions; ignored count/divider;
TSC writes forwards/backwards; near-u64-limit arithmetic; reset/INIT; pause/resume
and HLT wake; unchanged countdown mode. Verify unsupported configurations and
savevm/migration fail explicitly if not implemented. Tight no-early-fire
assertions belong in controlled virtual-clock tests; real TCG delivery latency
needs a finite generous timeout, not a hardware-latency promise.

Then on Spark2, boot unmodified Linux timer code with the identical patched
configuration: require actual `lapic-deadline` clockevent selection and repeated
timer interrupts/idle wake, not just a CPUID flag or successful boot. AluminOS
must discover frequency architecturally and pass arm/cancel/rearm/idle-wake
tests through its common timer API. Spark3 must pass the corresponding generic
timer tests, and both interrupt backends must pass before uACPI/input consumers.
Repeat the existing memory/display matrix for the changed x86 emulated CPU.
These are completion gates, not tests run by this research task.

**Correction to the dependency rationale:** uACPI `now_ns` and `stall` need a
calibrated monotonic **counter**, not inherently a deadline interrupt. A shared
counter interface backed by ARM CNTVCT/CNTFRQ and x86 RDTSC/CPUID frequency can
be implemented and verified separately; polling delay can use it with interrupts
masked. `sleep`/semaphore waits/deferred work need their actual callback semantics,
and q35 namespace loading still installs SCI. This technical distinction does
**not** authorize earlier consumers: under the explicit user requirement,
publish the counter/time service to uACPI only after both complete generic-timer
and TSC-deadline interfaces pass. The patch removes the emulation gap while
preserving that gate; it does not relabel a counter as a deadline backend.

This addendum used source/network reads only and appended only ADR-0012.
No implementation, build, tests, VM, remote runner, agents or commits.

## Desktop device configuration proof, 2026-10-26

The display case now explicitly adds modern `virtio-keyboard-pci` and
`virtio-tablet-pci` on both boards, with legacy disabled and modern enabled.
The focused configuration test failed before these arguments and passed after
on Spark3 input-config.D36JUgye. Both real display guests then discovered two
1af4:1052 functions with nonempty common/notify/ISR/device capability regions:

- Spark3 input.klD3BrzF, invocation run-1793036006034643598-1242614.
- Spark2 input.HMo5udMa, invocation run-1793036007668481666-862637.

Both aggregate runs pass, retain real screenshots, and report 4/8 total PCI
functions respectively. This establishes device presence only, not BAR extent
ownership, DMA queues, interrupt delivery, keyboard typing or pointer movement.
The prior timer and full-uACPI blockers above have been resolved in accepted
ADRs 0019 and 0021–0025; current work is exclusive BAR and DMA ownership.
