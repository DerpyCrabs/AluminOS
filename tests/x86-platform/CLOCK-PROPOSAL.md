# Image15 open timeout and proposed persistent x86 clock

Status: investigation/regression and proposal only. No board/kernel/clock,
fixture bound, native archive, theme cache or URL behavior changed; no guest
was rerun. Image15 remains bounded20-cycle nonfatal, full workflow failed.

## Authenticated failure mechanism

Image15 manifest a8409fae / source09d34f52 compiles test-browser-shell,
test-browser-shell-input and test-browser-gpu. The frozen Cargo feature graph
includes test-browser and excludes test-browser-local-desktop. Frozen Q35
network d2749ae0, browser_guest3afcebd3 and personality_backend8dc9c5fe match
its manifest. BootstrapHost uses the admitted reset-relative TSC clock.

The last presentation before the theme error is477965435017ns; the next is
478031678974ns. Thus the call occurs after the450000000000ns owner horizon
by at least27965435017ns. Its exact wall-hook sample was not logged. The
frozen browser Hooks install this wall function. Backend::open calls time()
before even resolving the path; wall maps Clock::read(None) to TimedOut and
the actual ABI maps that error to110. The clock unconditionally returns None
after450s for this profile. This deterministic policy rejection explains the
observed open/110 without requiring a filesystem or GC failure.

`test_clock_open.py SOURCE` authenticates the frozen source hashes and extracts
the actual whole Clock, wall, Backend::time/open, valid_time and errno paths.
It compiles the actual native-services types. Inert fixture context/IRQ/store
state supplies dependencies; it creates no hardware Host/Frames authority.
Twelve executed cases pass:450s succeeds,450s+1ns and the observed lower bound
return110 before any filesystem call, early missing returns2, late missing
returns110 before resolution, context-denied returns13, and the existing
local-desktop policy reaches the filesystem while still rejecting late initial
Clock admission. A mutation bypassing only self.time() fails the observed case.

Reproduce on mind with the private pinned Rust compiler on PATH:

```sh
python3 -B tests/x86-platform/test_clock_open.py target/clock-open-frozen15
```

Owned mind evidence: `artifacts/platform/clock-open-causality03.log`,
`target/clock-open-controls/production-lybgwf4b/` (extracted source, command and
per-case logs, mutation red), and retained run15 `clock-causality.json`.
The earlier fixture compile typo and all earlier results remain retained.
The frozen-source copy/pins come from the exact Spark2 image15 invocation;
`clock15-correlation.log` records authenticated features and serial bounds.

## Proposed implementation scope, pending review

Use fresh KVM_HC_CLOCK_PAIRING wall-clock samples, analogous to ARM's fresh
SMCCC PTP source. The hypercall returns host CLOCK_REALTIME seconds/nanoseconds
and a guest-TSC pairing into guest physical memory; unsupported clocksource/type
returns EOPNOTSUPP. The documented register ABI and layout are the contract,
not a Linux guest or new process service. See [KVM hypercalls](https://cdn.kernel.org/doc/html/latest/virt/kvm/x86/hypercalls.html)
and the [hypercall number](https://github.com/torvalds/linux/blob/master/include/uapi/linux/kvm_para.h).
Mind's current host clocksource is tsc; that is a prerequisite observation,
not proof that the actual guest hypercall succeeds.

1. Add a small x86 architecture protocol adapter with a checked64-byte repr(C)
   pairing layout and pure decoding tests. Require authentic KVM CPUID vendor
   discovery and supported CPU vendor for the correct vmcall/vmmcall conduit.
   Call number9, wallclock type0; preserve the documented ABI. Reject nonzero
   status, unsupported conduit, negative seconds, invalid nanoseconds, unexpected
   flags and checked-conversion overflow. A failed call must never reuse bytes
   from a previous sample. No fabricated UTC or reset-TSC epoch assumption.
2. A noncloneable clock-buffer lease owns an aligned zeroed RAM allocation and
   its authenticated contiguous GPA extent. Use existing Host allocation/live
   normal_physical_extent translation at setup, retaining the allocation for
   the whole clock lifetime; never translate an arbitrary caller integer or
   assume VA==GPA. Synchronous hypercall completion ends host write ownership.
   Sample with exclusive buffer access (fixed-home admission/local IRQ guard,
   bounded nonreentrant guard for the shared read API); return copied scalars,
   never a live mutable reference. No Host state lock across the hypercall,
   yield, callback or allocation on read. Keep the initial lane one-vCPU.
3. Store this owned source in the Q35 clock composition, installed before the
   native wall hook is exposed. A new explicit constructor receives the typed
   source; preserve the existing Clock::new/read finite path for old profiles.
   Initial admission compares fresh UTC against the authenticated launch stamp.
   Each later read obtains fresh UTC; the launch stamp supplies no returned
   timestamp. Pair the initial fresh sample with the actual monotonic origin
   and validate drift/counter regression/overflow as the ARM Clock does. Small
   realtime corrections are actual wall time, not a monotonic-time promise;
   large discontinuities fail closed. Errors remain explicit.
4. Gate it behind a closed opt-in x86 wall-clock selection/feature and matching
   authenticated launch contract. Do not silently enable local-desktop's
   stamp-plus-TSC exemption or increase300/450s. Keep existing diagnostic
   contracts/tests unchanged and add a separately named KVM wall-clock policy.
   Thread through the current typed Services/Backend hook, without a process
   protocol, security boundary, new filesystem driver or native JS changes.

The existing local-desktop exemption proves a distinct policy, but still derives
UTC from a launch stamp and TSC and cannot supply fresh host realtime. It is not
the proposed product clock. KVM wall-clock/system-time MSRs are another possible
source, but the wall offset is only guaranteed refreshed on writes and requires
versioned pvclock conversion; see [KVM MSRs](https://www.kernel.org/doc/html/latest/virt/kvm/x86/msr.html).
They are outside this first scope. No RTC fallback is proposed: it needs separate
CMOS/UIP/date-format/century/platform ownership and accuracy qualification and
must not silently replace an unsupported trusted KVM source.

## Proposed qualification before adoption

- Mind host protocol tests: KVM/conduit rejection, full ABI/layout, every error,
  stale-buffer poisoning, signed/nanosecond/overflow boundaries, exclusive lease
  and sample completion, initial freshness and later actual-sample behavior.
  Preserve the legacy boundary and extracted Backend causality regression.
- Narrow build-only image16 from exact15 guest/UI/native000867 inputs plus only
  reviewed clock/ownership/selection changes. Authenticate full source delta,
  compiler/ABI/native closure, real kernel and unchanged runtime topology.
- After parent review, one actual mind/KVM qualification: log fresh samples and
  source/status at admission and beyond450s, bracket UTC with authenticated host
  realtime captures, and prove actual backend open/read/close of the unchanged
  Default.ini after the old horizon. Then strict20-cycle physical input/theme/
  retire/reopen plus160-phase replay and quit0. Require actual elapsed time
  beyond450s; accelerated/fake counter injection is a host negative, not UTC or
  long-run guest acceptance. Keep the diagnostic and stack capture on failure.
- Unsupported KVM clock/error inputs must reject before service exposure; host
  protocol negatives first, and a separately reviewed actual guest negative if
  the closed runner can expose one without admitting arbitrary topology.

No test or runtime promotion is authorized by this proposal. Historical05/14
fatal causality and broader universal stability remain separate questions.
