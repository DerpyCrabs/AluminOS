# ADR 0053: Boot wall clock for native x86 TLS

Status: source qualification and integration recommendation; no guest acceptance.
Date: 2026-10-26. Scope: the exact ADR0052 single-CPU x86 launch only.

## Decision

The fastest integration is the authenticated host Unix-seconds module **plus
the absolute runtime clock**, not a delta starting at kernel initialization:

`unix_seconds = checked_add(boot_time_seconds, now_ns() / 1_000_000_000)`.

The retained boot sources support the no-TSC-write premise below. This preserves
time spent in OVMF and Limine, including a 60-second boot. Capturing `n0` at
kernel entry and returning `boot_time + (now_ns - n0)/1e9` discards that elapsed
time and does not meet the current-wall-time precondition. Capturing a pair is
valid only if its Unix member already includes the elapsed boot time.

This is a host-derived wall-time estimate with a specific error budget, **not
a proven one-second-accurate clock**. The present harness does not bound all
terms in that budget. Do not describe a successful TLS fixture as establishing
such a bound. For a requirement that excludes the unmeasured prelaunch delay,
the existing ACPI-discovered RTC is the concrete alternative below, with its
own firmware-write qualification. No certificate-date bypass, arbitrary epoch,
new CPU flag, or QEMU change is recommended.

## Exact evidence and trust boundary

Source references prefixed `E/` are on Spark2 at
`/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/source/`; `Q/` is
`/home/crab/qemu-tsc-deadline-invtsc/src/qemu-8.2.2/`. These are the retained
patched sources, not upstream substitutes. `L/` denotes members beneath
`Limine-12.9.4/` in
`target/remote-evidence/spark-2/input-handoff-focused/provenance/limine.tar.gz`.
That source archive's SHA256 is
`16a0c23e74b4e8fd8a9d66d1055a8b6bcc24fc18d6c4b7f14665e334bb1d264c`;
it is distinct from the release **binary** archive hash in xtask/dependencies.txt.

The original source qualification used QEMU
`f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`,
CODE `6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4`,
pristine VARS `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`,
BOOTX64.EFI `8a7214bfd8b9a044b780f1e71b2752dc12ecc25c06b9cf39ac6a0a341c802282`.
See toolchains/firmware/pins.json, evidence/patched-source-after.json,
evidence/build-command.txt and evidence/ovmf-no-net-ffs.txt. The build uses
X64 RELEASE/GCC5, SMM_REQUIRE=FALSE, SOURCE_DEBUG_ENABLE=FALSE and the recorded
normal Ubuntu OVMF flags; only the VirtioNet flash binding was removed.

The network-only harness now selects the libslirp-enabled derivative
`a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072`
(ADR0056). Its complete patched QEMU source inventory matches the original;
the change is build configuration and static libslirp linkage. The TSC/RESET/
WRMSR implementation underlying this qualification is unchanged. Other cases
retain the original binary. Firmware, pristine VARS and Limine pins above are
unchanged.

ADR0057's receive-header correction advances only the network pin to
`6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147`.
The sole source delta is `hw/net/virtio-net.c`; CPU/TSC implementation and
firmware inputs remain unchanged.

This relies on the existing trusted source/build correspondence, including
Limine's release source/binary correspondence; it is not a new reproducible-build
or exhaustive machine-code proof. Authentication must cover the closed FAT,
fixed boot configuration, fresh VARS and complete ROM set. No shell commands,
external EFI drivers/apps, EFI NIC ROM, boot intervention, resume/reset,
CPU/topology changes or later firmware reconfiguration are admitted. The VGA
legacy ROM has no CSM execution path. A different boot chain needs new review.

## QEMU clock and adjustment semantics

* `Q/hw/i386/x86.c:542`: deadline-mode `cpu_get_tsc` returns virtual nanoseconds
  plus unsigned `tcg_tsc_epoch`.
* `Q/target/i386/cpu.c:6724-6730`: RESET sets epoch to minus the current virtual
  clock. The field is in INIT-preserved state; INIT is not a new wall-clock
  origin. A later RESET would invalidate the proposed Unix calculation.
* `Q/target/i386/tcg/sysemu/misc_helper.c:151-159`: WRMSR index 0x10 replaces
  epoch with written value minus current virtual nanoseconds. A search of the
  retained target/i386 source finds only this assignment and RESET's assignment.
  Deadline writes at 0x6e0 arm a timer; they do not reset TSC.
* `Q/target/i386/cpu.c:7334-7350`: the deadline extension rejects maxcpus != 1,
  icount, replay, incoming migration, non-Nehalem/non-q35, nested virtualization,
  x2APIC, another requested frequency, **and CPUID TSC_ADJUST**. The TCG MSR
  implementation does not accumulate TSC writes in MSR 0x3b. Subtracting
  `IA32_TSC_ADJUST` is therefore not an available offset recovery technique;
  adding that CPU flag would fail this exact implementation's realization guard.
* `Q/util/qemu-timer.c:633-644`, `Q/system/cpus.c:211-228`,
  `Q/accel/tcg/tcg-accel-ops.c:209`, `Q/system/cpu-timers.c:74-135`: without
  icount, virtual time falls through to host monotonic `cpu_get_clock`, with
  offsets freezing time between VM stop and start. Slow instruction execution
  does not make this an instruction-count clock. Host scheduling delay while
  ticks remain enabled is included; an actual VM stop is not.

`arch/x86_64/time.rs:58-73` reads fenced RDTSC and converts the absolute ticks,
without subtracting a kernel epoch. `arch/x86_64/runtime.rs:203` forwards it.
Use the authenticated 1 GHz premise rather than silently accepting arbitrary
calibration error. Parent must preserve the no-TSC-write/no-reset invariant
through the TLS call as well as through firmware handoff.

## Firmware writer audit

The investigation searched the complete retained source for MSR primitives,
their C wrappers/bitfield helpers and assembly WRMSR sites, then inspected index
construction and build selection. Merely finding no named TSC constant is not
the argument. The material candidate families are:

| Candidate and source | Caller/condition and disposition |
| --- | --- |
| BaseLib X64/WriteMsr64.nasm:30-33; X86Msr.c:378-642 | Generic arbitrary-index primitive and read/modify/write wrappers. Must classify callers; these functions alone prove nothing. |
| UefiCpuPkg/Library/MtrrLib/MtrrLib.c:58-114, 371, 429, 2632-2666, 2802-2829, 2937 | Fixed table contains MTRR indices 0x250/0x258/0x259/0x268-0x26f; variable loops use 0x200 + 2*index and its mask, bounded by the CPU's MTRR count; default-type is 0x2ff. Setting/restoring memory attributes cannot select 0x10. |
| UefiCpuPkg/Library/BaseXApicX2ApicLib/BaseXApicX2ApicLib.c:123-172, 261, 344-350, 425, 503-520 | Generic-looking helper is called for APIC base 0x1b or 0x800 + APIC register offset/16; ICR is an APIC MSR. Exact launch excludes x2APIC. BaseXApicLib.c:116 likewise writes APIC base. |
| UefiCpuPkg/Library/MicrocodeLib/MicrocodeLib.c:30,104 | Microcode detection/load uses BIOS_SIGN_ID 0x8b and BIOS_UPDT_TRIG 0x79, not TSC. |
| OvmfPkg/PlatformPei/FeatureControl.c:33-54 | MP notification's WriteFeatureControl writes IA32_FEATURE_CONTROL (0x3a); TDX alternative names the same register. |
| UefiCpuPkg/Library/MpInitLib/MpLib.c:926,2522,2541; X64/MpFuncs.nasm:96-99,131-134 | NX/long-mode EFER 0xc0000080 and APIC-base configuration. No TSC synchronizer in this retained MpInitLib. One CPU excludes an AP synchronization/migration source of a different epoch. |
| OvmfPkg/ResetVector/Ia32/Flat32ToFlat64.asm:35-38; MdeModulePkg/Core/DxeIplPeim/X64/VirtualMemory.c:185 | Reset/long-mode and NX setup writes EFER. BaseLib DisablePaging64.nasm:64-67 and Thunk16.nasm:124-166 also write EFER. |
| OvmfPkg/Library/LoadLinuxLib/X64/JumpToKernel.nasm:50-53 | Explicit instruction bytes encode EFER WRMSR, not a hidden TSC write; Linux direct boot is not this Limine path. |
| RegisterCpuFeaturesLib/CpuFeaturesInitialize.c:970-1007 | Real arbitrary-index table executor, but not selected by OvmfPkgX64.dsc or the retained generated X64 AutoGen.h/Makefile bindings. Do not infer safety from its table abstraction. |
| SourceLevelDebugPkg/Library/DebugAgent/DebugAgentCommon/DebugAgent.c:2215 | Debugger can request arbitrary MSR writes. SOURCE_DEBUG_ENABLE is FALSE (DSC:34); null DebugAgentLib at DSC:223, conditional real debug bindings at :288,334,358. |
| PiSmmCpuDxeSmm/CpuS3.c:323,331 and SMM assembly/features | Table-driven arbitrary writes and SMM handlers are excluded by SMM_REQUIRE=FALSE (DSC:33) and actual no-SMM FFS inventory. No S3/resume is admitted. |
| SEV/GHCB and CcExit handlers, XenPlatformPei, IntelFsp2Pkg, UefiPayloadPkg | Other platform/CPU paths, not this ordinary Nehalem TCG boot. SEV writes target GHCB; exception emulation can forward a supplied MSR, but confidential-guest execution is absent here. Xen/FSP/payload modules are not the selected OVMF platform. |

The DSC's ordinary TimerLib is ACPI timer based (:151,279,366), not a library
which zeros TSC to start timing. The selected MpInitLib bindings are at
DSC:338,429,762,775,816,829. This source qualification, with the closed execution
conditions above, supports **no boot-stage write to IA32_TSC after RESET**.

## Limine writer audit

All text members of the retained archive were considered, including assembly
extensions such as `.asm_uefi_x86_64`, not just `.c` and `.asm`.
`L/common/sys/cpu.h:149-155` is the generic WRMSR wrapper. Its callers are:

* `common/mm/efi_pt.c:188,365`: program/restore PAT (0x277).
* `common/mm/mtrr.c:122-146,179-180,254-258`: MTRR default, fixed registers,
  and bounded variable slots (0x200 + slot*2), not index 0x10.
* `common/sys/lapic.c:383,425,428,465`: APIC base and x2APIC registers. The
  latter mode is excluded by the launch CPU, and is not a TSC write anyway.
* `common/lib/spinup.asm_uefi_x86_64:105-108`: EFER.
  `common/protos/limine_32.asm_x86:22,49-56` writes PAT/EFER;
  `common/protos/limine_asm.asm_ia32:123,241` writes EFER.
  `common/sys/smp_trampoline.asm_x86:51,55-89` writes PAT/APIC-base/EFER;
  there is no AP to start on this launch.

Calibration is not normalization: `common/entry.s3.c:41` calls
`common/sys/cpu.s2.c:138-166`, which reads CPUID or measures RDTSC across three
UEFI Stall calls, and stores a software frequency. It never writes TSC.
`common/sys/cpu.h:555-561` divides absolute ticks for boot performance data.
Thus calibration and the bootloader-entry timestamp do not remove firmware
elapsed time from the kernel's raw counter.

## Accuracy budget: do not hide the missing interval

Let `S=floor(host Unix time at stamp)`, `f` its discarded fraction (0 <= f < 1s),
`D` elapsed host time from stamp until the first counted VM execution after
initial RESET, and `P` subsequent time excluded by VM stops. Let `J` be the
signed difference accumulated between host realtime and monotonic elapsed time
(clock steps/slew/suspend semantics). With no TSC rewrite/reset:

`host Unix now - (S + floor(TSC/1e9)) = f + D + P + J + q`,

where `0 <= q < 1s` is final elapsed-seconds truncation. Without host clock
adjustments this is a conservative lag, less than `D + P + 2s`, not simply 1s.
The module itself contributes less than one second; the second floor contributes
another. Any offset added for D must be measured, not guessed.

`xtask/src/main.rs:381-410` stamps before closing/verifying the FAT, invoking
sha256sum, and writing the image manifest. QMP runner setup, process spawn and
QEMU machine initialization precede counted execution too. Those operations
have **no demonstrated numerical upper bound here**; a timeout after spawn
cannot bound pre-spawn hashing. No source-only investigation can honestly turn
“immediately before launch” into, for example, “under one second”.

Parent may use this minimal estimate for the bounded fixture only with an
explicit accepted/measured launch-error budget and no pauses/realtime jumps.
For strict certificate-boundary decisions, validate the whole uncertainty
interval against validity, or obtain a fresher clock; do not compensate by
disabling notBefore/notAfter or backdating the guest. Fresh one-day certificates
make a local success plausible, not proof of current-time accuracy.

## Concrete RTC alternative and its limitation

No launch flag or emulator change is needed to expose it. The existing Q35 LPC
creates MC146818 RTC (`Q/hw/isa/lpc_ich9.c:744-750`). Its AML publishes
`PNP0B00` and `_CRS` I/O resources (`Q/hw/rtc/mc146818rtc.c:1010-1027`), and
the FADT publishes the century register (`Q/hw/i386/acpi-build.c:163`). Discover
that namespace device, require enabled/present status and a valid nonconflicting
I/O resource, and derive index/data ports from that resource. Keep board
restrictions in qemu-q35; no generic hardcoded 0x70/0x71 fallback. FADT alone
does not supply the RTC I/O base.

`Q/system/rtc.c:37-45,71-85,141-169` defaults to UTC and QEMU_CLOCK_HOST;
`Q/util/qemu-timer.c:641-642` maps HOST to host realtime.
`Q/hw/rtc/mc146818rtc.c:754-764` initializes from host date;
`:86-92` advances with host-clock delta, including VM pauses; `:685-703`
refreshes calendar registers on reads. This avoids the boot-module hashing
delay and the TSC epoch problem. Read a stable full calendar snapshot with UIP
clear before/after, retry on rollover with a bounded deadline, check SET/running
and valid-RAM state, honor BCD/binary and 12/24-hour mode, use the discovered
century field, validate Gregorian fields and convert UTC with checked arithmetic.
Serialize index/data access, preserve the NMI-mask policy, and do not read
interrupt-status register C merely to obtain time. Read at TLS validation time,
or anchor a fresh RTC sample to a bracketed runtime sample and account for age.

**Do not overstate even this alternative:** retained OVMF
`E/PcAtChipsetPkg/PcatRealTimeClockRuntimeDxe/PcRtc.c:228-281,304-349`
reads the RTC during initialization, validates it, configures B, and calls
PcRtcSetTime with that saved value. `:630-662` rewrites calendar fields under
SET. Invalid fields use a default date. Therefore RTC has host origin but also
firmware read/rewrite truncation and elapsed-delay error; source alone does not
prove a universal one-second bound. Reject a default/stale date using the
authenticated host stamp as a sanity lower bound with its rounding allowance;
do not silently accept the firmware default. Calendar validity alone cannot
detect a small stale offset. Tight accuracy still needs an acceptance bound on
firmware rewrite delay. The current date (2026) lies in the ordinary valid range;
this does not justify arbitrary future dates.

## Handoff

Parent owns the private clock capability, checked arithmetic, trusted-launch
gating, chosen accuracy policy and actual native HTTPS verification. This ADR
qualifies the raw-TSC boot elapsed-time premise and explicitly leaves numerical
host-wall accuracy unproven where the harness has no bound. Only this Markdown
file was written. Investigation used source/archive reads and retained build
metadata; no builds, tests, VM runs, implementation changes or agents were run.

## Goal1c preserved browser window alignment (2026-10-30)

The preserved one-CPU browser closure was requalified after restoring its exact
historical source provenance without altering archives. Its final HTTPS request
in `run.XL7i9jtx` correctly failed `FailedToGetCurrentTime`: the board's owned
Clock expired at300 seconds although the Browser harness already authenticated
and bounded its complete run with a450-second window. This is retained as a
failed run, not counted as desktop/HTTPS acceptance.

For the explicit `test-browser` image only, the q35 owned Clock now uses that
same finite450-second cutoff. Network/CXX owned clocks and the legacy
`wall_time()` helper retain300 seconds. Timestamp-plus-RESET-relative-TSC,
checked arithmetic, no-TSC-write/reset/pause premises, independent host
realtime/monotonic divergence checking and leaf/CA validity over the entire
window are unchanged. There is no refreshed-clock claim or verification bypass.
Both exact nanosecond endpoints and one-nanosecond expiry are tested by compiling
the genuine board file with and without `test-browser` (7/7 tests in each mode).
The repaired browser guest is qualified separately in the x86 SMP evidence index.

Final one-CPU Browser run.ZXjzD0Wp passes both prelaunch/final450s host-window
checks and the complete desktop/HTTPS/input lifecycle. Its separate Browser TLS
fixture permits a30s handshake, matching the unchanged guest connection budget;
legacy fixture modes remain5s. A delayed-ClientHello negative/positive test
checks the actual TLS server behavior without disabling certificate/hostname
verification. This is still a finite fixture-clock qualification, not a new
accuracy bound or refreshed production clock.

The image15 clock/open causality fixture extracts the actual bounded clock,
native wall hook, file-open method and errno mapping. Its one unsafe operation
is test-only `ManuallyDrop::drop` for the sole Arc held by the inert OwnedFile;
the fixture destructor runs once and never exposes or reuses the dropped value.
There is no hardware, frame, mapping or production clock authority in that
fixture. Parent source review accounts for this exact one-site ceiling; the
event-only scheduler fixture has a zero-site ceiling. These tests do not extend
the finite policy or establish a refreshed clock.
