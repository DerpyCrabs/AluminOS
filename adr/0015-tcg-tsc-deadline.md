# ADR-0015: Opt-in system-TCG TSC deadline on pinned QEMU 8.2.2

Status: **host implementation and focused proof complete**, 2026-10-26.
AluminOS integration and its full acceptance matrix remain pending with the
parent. This implements the host-emulator decision in ADR0012's addendum;
the OS hardware contract is unchanged.

The ordered patch series, private build script, tests and retained proof are in
[board/qemu-q35/qemu-patches](../board/qemu-q35/qemu-patches/README.md).
Upstream base is `11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea` (v8.2.2).
The release archive SHA-256 is
`847346c1b82c1a54b2c38f6edbd85549edeb17430b7d4d3da12620e2962bc4f3`.

The accepted Spark2 artifact is
`/home/crab/qemu-tsc-deadline/build/qemu-system-x86_64`, SHA-256
`655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f`.
Use `pc-q35-8.2`, `-accel tcg`, `-smp 1`, and exactly
`-cpu Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce`.
The private firmware search directory is
`/home/crab/qemu-tsc-deadline/src/qemu-8.2.2/pc-bios`.

Patch order and SHA-256:

1. `0001-system-tcg-tsc-deadline.patch`:
   `458db9a9024bfba892107b688a460c15e89188fa383caf87ba7d48578c376770`.
2. `0002-tsc-deadline-tests.patch`:
   `23cde762bf1d02d834fae7f1ad84ece71936324bffa095f218606f1d4c6504b1`.

The normative source read was
[Intel SDM revision 089, Vol. 3A §12.5.4.1](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf),
PDF SHA-256 `1eb81360c636a723fb34610a1deef276e98e1fc331ac08b380114079664add20`.
The existing QEMU `cpu_get_tsc`, APIC countdown scheduling, delivery/IRR/priority,
reset, TCG MSR translation and VMState paths were inspected before extension.

## Behavior

Only the explicit system-TCG opt-in changes TSC time. It is virtual nanoseconds
at exactly 1 GHz plus a writable unsigned per-vCPU epoch, separate from SVM's
`tsc_offset`. RDTSC, enabled RDTSCP, IA32_TSC and deadline comparisons use that
clock. CPUID leaf 0x15 reports a 1:1 ratio and 1 GHz crystal, with a sufficient
maximum leaf. RESET establishes a zero-based epoch; INIT preserves the epoch.
QMP pause stops time; HLT allows virtual time and timer delivery to progress.
This is not cycle-accurate CPU performance.

IA32_TSC_DEADLINE is the existing CPU architectural field, not a second shadow
register. Access without the feature raises #GP. Outside LVT timer mode `10b`,
reads return zero and writes do nothing. In deadline mode, nonzero writes
arm/rearm, zero cancels, and expiry clears the field before routing one event
through ordinary APIC local delivery. Mode changes disarm; ignored initial-count
writes retain readback, current-count reads zero, and the divider cannot change
the deadline rate. Separate disarmed-countdown state avoids accidentally
restarting the old countdown after a mode transition. Masking suppresses delivery
without stopping time. Cancellation does not retract an already pending IRR bit.

MSR updates and callbacks are serialized by QEMU's BQL. MSR translation has an
I/O boundary and WRMSR ends its translation block. TSC writes rebase and reevaluate
the deadline, without cancelling a timer in ordinary countdown mode. The callback
rechecks unsigned TSC and detects crossing a target before a late-callback wrap.
Future delays use unsigned subtraction, one-second maximum scheduling chunks,
and a checked signed virtual-clock addition. At exactly one tick/ns, upward
rounding is exact; there is no fractional truncation. Exhausting QEMU's own
signed virtual-clock range aborts explicitly rather than wrapping or spinning.

The first implementation supports only Nehalem-v1, pc-q35-8.2, system TCG,
one current/maximum vCPU, xAPIC and exactly 1 GHz. It rejects icount/replay,
nested virtualization, x2APIC, TSC_ADJUST and Hyper-V extensions, alternative
CPU/machine configurations and incoming migration. Runtime x2APIC/base-relocation
attempts #GP. Unsupported frequencies are checked before kHz truncation, and
runtime frequency changes are rejected. Migration/savevm are blocked by an
unmigratable VMState sentinel; CPU preload independently rejects loadvm.
No migration compatibility is claimed for the new epoch/APIC state.

The default feature-off timebase and feature filtering remain on their existing
paths; the required #GP for absent deadline MSR access intentionally replaces
upstream's unknown-MSR ignore/zero behavior. KVM/HVF code is unchanged. There is
no QEMU detection, emulator constant or substituted timer backend in AluminOS.

## Proof and integration boundary

Spark2 built both unpatched and patched QEMU with identical configuration, GCC
13.3.0, private Meson 1.2.3/Ninja 1.13.2, and pinned private development headers.
Pixman, standard VGA and VNC are enabled. Nothing was installed over system QEMU;
no apt/sudo, Spark1 work, local builds/VMs, agents or commits were used.
[Provenance](../board/qemu-q35/qemu-patches/proof/provenance.txt) records the full
configuration, compiler versions and artifacts.

The same real CPL0 guest fails on unpatched 8.2.2 and passes on the final binary.
Focused tests cover MSR access/readback, CPUID frequency checked against HPET,
future/equal/past, cancel/rearm, single delivery/clear, HLT, mask/IF/TPR/EOI,
mode changes, initial/current count and divider, TSC epoch writes, u64 extremes,
reset/INIT, pause/resume and ordinary countdown. QEMU's qtest executable tests
migration/savevm rejection and the actual shared scheduling arithmetic at
controlled boundaries. See the finite bounds and precise scope in
[tests/README.md](../board/qemu-q35/qemu-patches/tests/README.md).

The final binary also booted the pinned unmodified Linux kernel image
`7ca8265d776950dd3cdfb8eab7ee33978d139125e09bcf2a3a4ff482b7d5728c`
(artifact reports 7.2.11-arch1-1). Linux selected **lapic-deadline**, completed
20 timed sleeps, and increased its local timer interrupt count **2733 → 2782**.
The machine/CPU/firmware/device configuration matches the main CPL0 proof;
only the payload and boot arguments differ. The minimal test initrd hash is
`9a6cd9d8a5fedadb95d52a708361df8cbceeb1a2da2def6d8a8a067a57152ef2`.
[Exact command](../board/qemu-q35/qemu-patches/proof/linux-command.txt),
[artifact hashes](../board/qemu-q35/qemu-patches/proof/linux-artifacts.sha256)
and [serial evidence](../board/qemu-q35/qemu-patches/proof/linux.log) are retained.

This resolves the missing host facility with focused evidence, not the parent's
AluminOS acceptance gates. The parent must select/enforce the exact binary/hash
in its harness and dependency manifest, preserve its OVMF/device configuration,
run the AluminOS x86 deadline and ARM generic-timer/controller tests and the
memory/display matrix, and only then publish the time/interrupt interfaces to
uACPI/input consumers. Those kernel/harness/policy files were outside this task's
ownership and were not edited here.

## Correction: advertise the opt-in invariant TSC (current integration pin)

The initial frozen host artifact above was **insufficient for the real AluminOS
capability contract**. The parent ran the OVMF AluminOS fixture and received
`Timer(Unsupported)` before enabling the timer. Its existing check correctly
requires CPUID.80000007H:EDX[8], in addition to TSC, deadline and complete CPUID15.
No kernel capability checks were relaxed.

A focused CPL0 test on the untouched frozen binary confirmed CPUID1 ECX
`81982201`, EDX `078bfbfd`, extended maximum `80000008`, and CPUID80000007 EDX
`00000000`. The same test now passes on the corrected candidate with EDX
`00000100`. The first run's deadline functionality proof remains valid, but it
did not cover this required capability predicate.

[Intel SDM revision 089, Vol. 3B §19.17.1](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf)
defines invariant TSC as a constant rate across P/C/T states. The existing opt-in
counter already derives its 1 GHz rate from virtual nanoseconds independently
of those guest states and continues through HLT. Explicit IA32_TSC epoch writes
do not change the rate. QMP stop is suspension of the virtual machine, not a
guest P/C/T transition. Thus advertising invariant TSC is legitimate for this
mode without changing the timebase or guest hardware interface.

The narrowly scoped appended patch is `0003-opt-in-invariant-tsc.patch`, SHA-256
`5f60d041e065fda464cd06f74261d6afef1f3ae7630f267ef7d075b8d4438031`.
It sets the architectural feature and sufficient extended maximum in the opt-in
realization path, allows that feature through only that CPU's TCG filter, and
adds the exact required predicate to the CPL0 tests. The global TCG feature mask,
feature-off behavior and KVM/HVF paths remain unchanged. Patches 0001/0002 and
all original proof files remain unchanged.

**Current tested binary:**
`/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64`

**SHA-256:**
`f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`

Use the same CPU options, pc-q35-8.2, TCG and single vCPU specified above. The
corresponding private `-L` path is
`/home/crab/qemu-tsc-deadline-invtsc/src/qemu-8.2.2/pc-bios`.
The original binary still hashes to `655a6374…`; its root/resources were not
modified. The candidate was built in a distinct directory on Spark2 with
`ninja -j8`, limiting both C and C++ work to eight concurrent jobs.

The red-first capability test, previously relevant deadline/clock tests, qtest,
and feature-off assertions pass on this candidate. Unmodified Linux on the
identical final binary again selects **lapic-deadline**, completes 20 sleeps,
and increments LOC **2810 → 2860**. Updated
[provenance](../board/qemu-q35/qemu-patches/proof-invtsc/provenance.txt),
[capability proof](../board/qemu-q35/qemu-patches/proof-invtsc/capability-candidate-green.log)
and [Linux proof](../board/qemu-q35/qemu-patches/proof-invtsc/linux.log) are retained
separately. Parent owns the x86-only OVMF/AluminOS rerun; no parent harness,
kernel, dependency or policy files were changed here.
