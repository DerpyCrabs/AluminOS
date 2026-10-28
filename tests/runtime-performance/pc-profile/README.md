# Flat guest PC profile

`python3 analyze.py PERF_REPORT_D.txt EXACT_NM_n_S_C.txt --pid PID --tid TID --output result.json`

Inputs are retained `perf report -D` text and `nm -n -S -C` from the exact final
linked ELF. SHA256s and filters are recorded. Default context is misc low bits 4
(guest kernel), matching AluminOS's EL1 execution. `--start`/`--end` are absolute
perf timestamps in ns, start-inclusive/end-exclusive. `--slide` subtracts an
observed runtime-minus-ELF load offset; default zero. No slide is guessed.
The strict sample parser accepts either timestamp-only or CPU/timestamp prefixes
from `--sample-cpu` and reports selected-sample CPU counts.

Only positive-sized T/t/W/w symbols form half-open ranges. Same-address aliases
share a range and count once. Unsized aliases at that address are retained;
unsized-only labels do not claim following padding. Overlapping distinct ranges
fail explicitly. Unknown sample and period percentages are reported separately.

Categories use explicit names/prefixes in classify(), not caller inference.
OS/Rust includes named Rust core/alloc/compiler_builtins and AluminOS symbols;
libc/frg includes a small explicit libc list, mlibc/frg prefixes and diagnostic
helpers; raster includes explicit Skia namespaces and SkRasterPipelineStage neon
or portable functions; engine includes JS/Web/AK/GC/Core/Gfx. Other is deliberate.
This does not establish ownership for every third-party routine, caller paths,
callchains, or whether a raster function was called by OS versus browser.

`period` weights approximate sampled cycles when the event is cycles. Frequency
mode adapts periods: initial period=1 samples inflate raw counts but contribute
only one cycle each to period totals. Both measures are retained. Hardware skid,
interrupt masking, KVM attribution and sampling overhead limit interpretation.
Do not infer benchmark speed or causality from the profile alone. CPU placement
and host frequency class must be recorded externally; mixed-core unpinned Linux
and native runs are not controlled performance comparisons.

Pilot checked 2026-10-28 against /tmp/os-perf-pilot-raw.txt and
/tmp/os-string-profile-symbols.txt: PID2768850/TID2768921, misc4, zero slide;
291 samples, summed period10,944,245,441, three period=1 entries, zero unknown
samples or period. Addresses resolve directly to final ELF high virtual ranges
(e.g. 0xffffffff80001a80 memcpy). These are runtime virtual PCs, not physical
addresses. Pilot spans arbitrary activity and is not a benchmark phase result.

Full diagnostic capture: /tmp/os-perf-benchmark-raw.txt, same PID/TID and exact
symbols, zero slide: 33,460 selected guest-kernel samples, all CPU5, 340.156s
first-to-last span, summed period1,245,977,592,613, zero unknown samples/period.
Three period=1 entries contribute only 3 of the weighted total. Largest flat
symbol weights: u128_div_rem19.581%, BootstrapHost::delay17.665%, bytecode
interpreter6.007%, frg slab_allocate5.303%, memcpy2.154%. These are sampled flat
PC shares; they do not prove caller relationships or benchmark-only phase shares.
The diagnostic run scored24.74 with CPU5 pinning; instrumentation and placement
prevent interpreting it as a production comparison to earlier unpinned runs.

Coverage gap: final local `t strlen` at 0xffffffff801610b8 comes from compiler
builtins rather than the instrumented mlibc default alias. A zero mlibc strlen
counter therefore does not establish absence of strlen calls. This capture has
no sampled PC in that symbol, which also cannot establish zero calls.

## Updated OS implementation profile

run.0V3CqwGS with osruntime03 plus heap/clock/compositor changes completes26.27,
all480steps, unchanged30known Inferno errors. Genuine engine archives unchanged.
360second host-PC capture has35,365samples, allCPU5, zero unresolved periods,
1,326,961,857,913weightedcycles. Archive in evidence/native02/. QEMU thread names
were generic, so all verified QEMU threads were attached with guest-only filtering.
No guessed guest PID or process identity is used. Exact final ELF symbols resolve
the native shared-address-space PCs directly.

Flat weights: Host::now_ns43.595%, bytecode interpreter5.600%, frg slab_allocate
4.905%, memcpy2.105%, CpuRenderer0.608%, frg deallocate0.824%. The earlier wide
division/heap/compositor hotspots are reduced; shares across windows are not
normalized per benchmark step or proof of isolated causal gains. Clock samples
include busy waiting outside scored work; never interpret43.595% as achievable
score improvement. Precise-PC attribution is limited by sampling skid.

Within slab_allocate,79.2% of its sampled periods fall on STP immediately after
a dependent free-list LDR. This motivates working-set tests, not an assertion
that the store itself is expensive. New1..512MiB actual-frg/glibc host matrices
still favor frg; next-node prefetch only repeats a gain in512MiB allocator-only
random churn, with other gains disappearing or small regressions. No production
prefetch change follows. Likewise private SIMD copy has material overlap
regressions and is not adopted. See allocator/working-set/ and simd-copy/.

Inspected pinned LibGC::Heap: GC threshold follows live-cell bytes, with4MiB
minimum; it does not use reported physical RAM. No OS memory-reporting defect
was demonstrated as a cause of the score gap.

## Linux profiling correction

A fresh unchanged Linux guest run completes29.09 (all480steps), but guest
perf cycles capture has zero samples. A2second CPU-bound pilot confirms cycles
and instructions remain0 while task-clock records~1.8s. The precise virtual
PMU cause is not yet established; heterogeneous host PMU selection is only a
hypothesis. Do not attribute a Linux function profile to that capture.
Software cpu-clock pilot produces178samples and resolvesPython functions. A
separate fresh browser run uses software sampling; that measures sampled CPU
time, not hardware cycles. No benchmark or browser changes were made.

The software-sampled run completes **29.98**, all 480 steps, with the same 30
known Inferno errors. Its 29,214 samples and result image are retained in
`toolchains/linux-comparison/evidence/profile-cpu5-02`. Whole-window sampling
includes unscored cleanup and idle time, so its function percentages cannot be
used as scored-time weights. The retained Linux target remains **30.49**.

## Explicit idle attribution

`prepare-idle-profile.py` operates only on a fresh remote diagnostic checkout.
It outlines the existing 50-microsecond dispatcher wait and forces the clock
call chain into that symbol. Inspect the final ELF disassembly before accepting
attribution: the first attempt still called a shared `Host::with` specialization
and was stopped, with no completed benchmark (`evidence/idle-failed01`).
The corrected transform includes that boundary and the architecture timer chain.
It changes diagnostic code generation, not wait duration, dispatch policy or
clock semantics. No diagnostic score establishes a production improvement.

`record-guest.py` checks QEMU executable identity and all-thread CPU5 affinity
before collecting guest-only cycle samples. It stops at a benchmark result or
guest termination, with a bounded recording lifetime. `OS/idle` names only the
outlined symbol; other samples can still include startup, unscored cleanup,
other waits and interrupt handling. They are not a scored-work profile.
The rpmalloc category uses public prefixes and an explicit private-symbol list
from the pinned rpmalloc object; it deliberately does not claim arbitrary
`heap_*` functions. Parser/classification tests run on Sparks.
