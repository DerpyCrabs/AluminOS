# ARM SMP acceptance record — 2026-10-29

The six-stage ARM SMP goal is accepted within the explicit user-corrected scope.
The final native4 result is30.99runs/min; no default artifact is promoted.
Historical records retain the status that
was true when they were collected. The final disposition here supersedes their
outdated next-work statements, without changing their raw evidence.

The user's scope correction preserves Ladybird execution semantics: existing
pthreads may execute in parallel, but owner-local decoder work is allowed.
The withdrawn codec replacement and ADR0119 are not part of the implementation.

| Requirement | Authoritative evidence | Disposition |
| --- | --- | --- |
| Stage1: secondary bring-up, per-CPU timer and CPU0 SGI | stage1-red.json, stage1-green01.json, stage1-topology.json | Red/green; discovered topology additionally exercised at1/2/3/4/8CPU |
| Stage1: existing applicable ARM one-CPU images | final-onecpu-inventory.json |12 default cases and explicit browser/mapping/memory/owner-ledger cases pass; x86-only cases explicitly excluded |
| Stage2: concurrent allocation/map/protect/unmap and faults on every CPU | stage2-complete-gate.json, stage2-tlbi-negative.json, stage2-retirement-topology.json | Four-CPU concurrent stress and negative TLBI controls; additional1/2/3/4/8CPU primed-access retirement matrix |
| Stage2: shared frame/heap/ledger/surface/registry/executor services | ADR0116 consolidated measurement table; stage2-complete-gate.json and linked service records | Explicit exclusion/publication and focused measurements; presentation-specific contention is not isolated |
| Stage3: fixed-home schedulers, Send transfer, cross-CPU wait/wake and WFI/SGI | stage3-million.json, stage3-wait-domain.json, stage4-runtime-topology.json, final-million.json | Current million-wake gate: zero lost wakes, mean2876.571264ns; unpinned publication-to-receipt measurement, not pure IPI latency |
| Stage4: existing public pthreads, TLS, mutex/condvar/join, parked owner executor | stage4-pthread-sync.json, stage4-browser-owner.json, stage4-browser-shared.json | Real personality paths, remote owner wake and shared-home regression pass |
| Stage4: secondary worker panic terminates while peers progress | stage4-worker-panic.json, stage4-owner-http-panic.json | Owned native Rust task boundary, explicit join42 and peer progress; arbitrary C++/masked panic remains fail-stop |
| Stage5: Google HTTPS consent/search/scroll at4CPU/8GiB | stage5-final-google/acceptance.json and four inspected captures | Pass by actual input/capture review; diagnostic harness itself intentionally reports unverified |
| Stage6: native1 | stage6-shared-native1/evidence.json |31.48runs/min,10iterations/16suites/480steps, first cold navigation without reload |
| Stage6: Linux4 | stage6-linux4/acceptance.json, final-linux-comparison-provenance.json |30.20runs/min; actual stock multiprocess evidence; same QEMU/machine/CPU/8GiB/pinning verified against final native4 |
| Stage6: native4 and final comparison/profile | stage6-final-native4/evidence.json and inspected final.png; comparison.md |30.99runs/min,480steps; 23,443 guest profile samples,93.96% of sampled cycle periods onCPU0; below native1, no promotion |
| ARM acceptance; preserve x86 behind same interfaces | ADR0115, HACKS.md X86-SMP-DEFERRED, final source audit | x86 remains single-CPU, expiryM2; no x86 SMP acceptance |
| Unchanged browser/dependency/mlibc/workload inputs | final-input-provenance.json, frozen manifests, final-native-source-delta.json |78 native inputs verified after both completed runs; manifests byte-identical. Only intervening source change is excluded from both SMP configurations |
| I1/I2/I8/I10 and architecture boundaries | audits/2026-10-29-smp-final-source.md; ADR0115–0118 | Independent source/design review; typed ownership transfer, no daemon/message bus/serialized native IPC |
| Real ordering, per-CPU IRQ token contract, broadcast TLBI/BBM retirement | ADR0116, ADR0108 supplement, stage2 negative/stress/retirement evidence | Acquire/release exclusion, inner-shareable broadcast completion, retained backing until quiescence; local masking is not SMP exclusion |
| Fixed affinity without four-CPU or browser policy in generic kernel | ADR0117, kernel/src/thread_affinity.rs, stage4-runtime-topology.json | Caller-selected immutable homes from discovered CPU set; owner-only web task/microtask consumption |
| Unsafe budget and safe components | final-source-policy.json, unsafe_budget.toml, independent source audit | Current benchmark snapshot passes source/budget policy; independent audit records reviewed unsafe boundaries |
| Runner/toolchain/build constraints | Per-run commands, final-host-*.json, final-onecpu-inventory.json | Remote spark2/3 work, pinned nightly-2026-10-26, at most4 jobs in final runs; no desktop browser or local test |
| No default artifact promotion | comparison.md and final disposition | No promotion:30.99 exceeds Linux4=30.20 but is below native1=31.48 |

All raw serial/QMP/build/profile data remains on the runners at the recorded
paths. Compact records preserve hashes and actual rendered captures. Host
checks supplement guest tests:527 workspace tests,105 separate-workspace tests,
and the retained supplemental fixture/source-policy checks passed.

Limitations are explicit, not new implementation work: no preemption, migration,
x86 SMP, GPU, allocator replacement, timer tuning or full component restart.
Native HTTP panic isolation does not authorize unwinding through foreign frames.
Presentation holds the global mapping lock; its isolated hold/wait cost is not
measured. Independent source review could not reconstruct literal per-file edit
frequency from the accumulated uncommitted diff; it records its sample and extra
high-risk reads. No external issue tracker is configured; arch findings are
retained locally in the independent audit.

The comparison is three single observations, not a significance test. Retained
Linux portable platform patches, compiler/frontend/display differences and
WebDriver launch flags are disclosed in comparison.md. A native-only99Hz guest
cycle profile is diagnostic evidence, not exact scored wall-time accounting.


Final disposition: native4 exceeds Linux4 by2.62% but trails native1 by1.56%.
The current native1 control is31.48 versus the historical accepted31.47; this
single observation shows no measured score loss, not a statistical guarantee.
Four CPUs do not improve this workload's throughput. CPU0 accounts for93.96%
of sampled active guest cycle periods; engine70.63%, OS/Rust10.65%, rpmalloc8.14%.
The profile supports concentration on the owner, not a causal attribution of the
small score difference. No browser/workload changes are proposed to improve it.
Final QEMU and perf processes terminated; Linux comparison remains paused.

Independent final evidence disposition is in
[audits/2026-10-29-smp-final-source.md](../../../audits/2026-10-29-smp-final-source.md).
Its sole remaining gate was this native4 completion/result/profile/input provenance
and final reconciliation. Those records now exist; no new implementation change
followed that review. The final capture visibly shows30.99, and retained original
JSON proves10iterations/16suites/480steps. The native-only profile spans setup to
shutdown; its finish file follows the result file, so SIGTERM is not by itself
an early-cutoff finding. All78 frozen input hashes match after completion.

## Goal1b follow-up

**Historical evidence, not current Goal1b acceptance.** Subsequent audit found
an incomplete fixture, unequal timing endpoints, unverified profile clock and
different VM backing preparation. Those defects are recorded in COMPARISON.md;
the retained 60-load table and 31.02 control below must not qualify the current
candidate. Corrected observation, complete fixtures, fresh Linux VMs and bounded
TLS resumption require new matrices and a new official Speedometer control.
The earlier independent source review does not cover these subsequent changes.

The preceding six-stage record describes its original reviewed snapshot. The
[Goal1b comparison](../page-load/COMPARISON.md) adds the real10,000-request guest,
60 visually accepted page loads from62 attempts, observed-navigation per-CPU
profiles, and one final native4 Speedometer control at31.02runs/min. All classified
native4 network/TLS samples are on CPU2. Frozen ImageCodec remains owner-local
because its archive ABI creates no decoder thread.

Exact navigation exposed the separately documented ADR0097 retained-reader
failure. Its OS snapshot-at-replacement correction preserves the ownership guard
and frozen archives; focused tests and real guest qualification cover the new
change. The prior independent review is not claimed to cover that later correction.
ADR0108's stale draft-status statement is corrected; its multi-CPU cross-reference
and ADR0116's VAAE1IS wording remain explicit. Two rejected Google resource loads
and their unresolved connection cause remain recorded, rather than being replaced
silently. No default artifact is promoted.
