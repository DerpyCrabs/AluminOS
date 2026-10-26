# QEMU system-TCG deadline review — 2026-10-26

**Verdict: conditional approval of the frozen host facility.** No blocking
implementation defect found in the reviewed system-TCG configuration. This is
not acceptance of the requested AluminOS x86 TSC timer backend or the whole
platform goal. The parent must finish exact binary/resource selection and the
actual OVMF/AluminOS fixture acceptance before treating the platform gap as
closed. No fallback timer is approved by this review.

Reviewed `board/qemu-q35/qemu-patches` and `adr/0015-tcg-tsc-deadline.md`, including
both patches, build/guest/control-plane/Linux scripts and saved proof. Read the
patched and unpatched upstream QEMU sources on Spark2 where surrounding behavior
matters. No builds, tests, VMs, implementation edits, agents or commits were
performed. The only authored file is this audit. Hash verification and remote
source inspection were read-only; Spark1 was not accessed.

## Frozen artifact and provenance

The accepted binary is Spark2
`/home/crab/qemu-tsc-deadline/build/qemu-system-x86_64`, SHA-256
`655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f`.
An independent read-only `sha256sum` on Spark2 matched this exact value. It
supersedes earlier binary hashes. The reviewed patch hashes are
`458db9a9024bfba892107b688a460c15e89188fa383caf87ba7d48578c376770` and
`23cde762bf1d02d834fae7f1ad84ece71936324bffa095f218606f1d4c6504b1`.
Both local package and proof checksum manifests verified successfully.

`proof/provenance.txt:16–35` records the configuration, upstream base
`11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea`, release archive, patches, binary,
guests and bundled firmware hashes. `build.sh` reconstructs source from the
hash-checked archive, applies patches with zero fuzz, removes stale source via
checksum rsync, and compares duplicated guest sources. This is adequate recorded
provenance for the frozen artifact; it is not an independent reproducible-build
claim. The private dynamic libraries/toolchain are recorded as well.

Approval is limited to `pc-q35-8.2`, system TCG, one current/maximum vCPU,
Nehalem-v1 with the explicit deadline opt-in and advertised deadline feature,
1 GHz virtual TSC, and xAPIC. The documented exact CPU string includes `enforce`.

## Architectural review

Primary reference: [Intel SDM revision 089, Vol. 3A §12.5.4.1 and adjacent APIC
sections](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf).
The browser could not ingest the large PDF; I read the retained Spark2 SDM text
and independently verified its PDF SHA-256 as
`1eb81360c636a723fb34610a1deef276e98e1fc331ac08b380114079664add20`.
The deadline section specifies an unsigned 64-bit comparison, at most one event
per arm, zero cancellation, ignored initial-count writes, zero current count,
mode-transition disarming, and ordered MSR accesses. It also explicitly allows
an already-generated interrupt to survive cancellation or postponement.

- **MSR/APIC contract:** patch 0001 lines 244–281 and 325–437 use the architectural
  `env.tsc_deadline` field, gate access, ignore arms outside deadline mode,
  cancel/rearm the shared APIC timer, clear the MSR before local delivery, and
  disarm on mode transitions. The separate countdown-disarmed state prevents
  stale initial-count state from restarting after a deadline transition.
  Initial-count readback is retained, writes are ignored in deadline mode,
  current count reads zero, and the divider does not affect deadline rate.
- **No-early arithmetic and clock coherence:** patch 0001 lines 235–241,
  299–307, 336–358 and the new `tsc-deadline.h` implement one tick per virtual
  nanosecond plus an unsigned writable epoch. Future subtraction stays unsigned;
  one-second chunks avoid narrowing huge deltas; addition to the signed QEMU
  clock is checked. The callback rechecks the target and recognizes an unsigned
  wrap since its last sample. Epoch writes reset that sample, so a backward TSC
  write is not mistaken for natural wrap. Zero is cancellation, not a target.
  Signed virtual-clock exhaustion fails explicitly. RDTSC and RDTSCP both use
  upstream `helper_rdtsc` (`target/i386/tcg/misc_helper.c:64–75`,
  `translate.c:6126–6131` in the patched tree); RDMSR(TSC) and comparisons use
  the same clock. Nested virtualization is excluded, avoiding a competing SVM
  offset. CPUID 0x15's 1:1 ratio and 1 GHz crystal agree with this timebase.
- **Ordering, masking and EOI:** MSR mutation and timer callbacks use BQL
  serialization; the translator marks MSR I/O and ends WRMSR's translation
  block. Deadline expiry uses upstream `apic_local_deliver`
  (`hw/intc/apic.c:141–170`), preserving mask handling and ordinary IRR/ISR,
  priority and EOI behavior. A masked expiry clears the arm without delivery;
  cancellation does not remove a previously pending interrupt. This matches the
  distinction between timer generation and CPU interrupt acceptance.
- **Pause, RESET and INIT:** QEMU virtual time supplies both the TSC and timer,
  so pause freezes them together, while HLT permits clock/timer progress.
  RESET rebases the epoch. The epoch lies inside `start_init_save` /
  `end_init_save` (`target/i386/cpu.h:1630–1710`); upstream `do_cpu_init`
  (`target/i386/helper.c:583–604`) restores that region after CPU reset, then
  calls APIC reset, which clears the deadline and deletes the timer. This
  preserves TSC across INIT while clearing the arm.
- **Feature/configuration boundaries:** system-TCG autoenable/filtering checks
  remove deadline support without opt-in. Unsupported CPU/machine, frequency,
  SMP/maxcpus, icount/replay, incoming migration, nested virtualization,
  x2APIC, TSC_ADJUST and Hyper-V feature configurations are rejected. The raw
  requested frequency is checked before kHz truncation. Runtime frequency
  changes are constrained. The opt-in is rejected for KVM; its timer/MSR
  implementation is not replaced. Feature-off retains the old system-TCG
  clock and countdown path, with the documented deliberate exception that
  absent deadline MSR access now raises #GP rather than unknown-MSR zero/ignore.
- **Migration:** the unmigratable VMState sentinel is registered for the opt-in;
  upstream `migration/savevm.c:1224–1234` consumes that flag. CPU preload also
  rejects loading into the opt-in CPU. The missing epoch/APIC migration fields
  are therefore an explicit unsupported boundary, not claimed compatibility.

The upstream source line references above are relative to
`/home/crab/qemu-tsc-deadline/src/qemu-8.2.2/`. Patch line references are relative
to the checked-in patch text, not generated source line numbers.

## Evidence and remaining acceptance boundary

The retained CPL0 source executes real instructions and LAPIC MMIO, including
MFENCE after LVT writes. Saved red/green results use the same guest against
unpatched/patched QEMU. The guest checks timer delivery time against its target,
single delivery and clearing, cancel/rearm, HLT, masking, IF/TPR/EOI, pending
interrupt cancellation, mode changes, TSC writes, near-u64-boundary delivery,
countdown, CPUID/TSC/HPET coherence and enabled RDTSCP. Pause/reset/INIT evidence
is retained separately. The qtest arithmetic checks cover the shared helpers;
they do not substitute for real CPU delivery proof. The INIT test proves
clearing, not an independently measured TSC-retention interval through firmware;
the documentation states this limit correctly. KVM preservation is a source
review conclusion, not a newly executed KVM regression test.

`proof/linux-command.txt` and `proof/linux-artifacts.sha256` identify the same
frozen QEMU binary, pinned Linux image and initrd. `proof/linux.log` records
`current_device = lapic-deadline`, LOC increasing from **2733 to 2782**, the
sleep-success marker and clean poweroff. `tests/linux-init.c` invokes twenty
10 ms nanosleeps and checks their return values; it does not implement or inject
a timer backend. This is substantive Linux clockevent evidence, with the
documented limit that the kernel is artifact-pinned rather than independently
source-built/audited here.

The retained runs use bundled SeaBIOS. They do not establish behavior under the
parent's OVMF/AluminOS fixture. ADR0015 lines 107–113 correctly retain that
boundary. Conditional approval requires the parent to enforce the frozen
binary and required private firmware/ROM resources and complete the actual
AluminOS x86 deadline/interrupt acceptance plus the already-required ARM and
memory/display regressions. Those are existing integration gates, not requests
for redundant host hardening. No guest OS timer backend is claimed to exist by
this review, and the requested x86 TSC timer platform gap remains blocking until
its real fixture and backend acceptance are complete.
