# ADR0108: whole-owned ARM block mappings

SMP extension (2026-10-28): [ADR0116](0116-smp-memory-ordering.md) adds the
cross-CPU rules to this journal. A shared mapping-owner lock spans expected-word
validation, descriptor break, broadcast all-level/all-ASID VAAE1IS (or VMALLE1IS),
DSB ISH completion, replacement publication and metadata commit. Retirement and
backing reuse wait for architectural completion on every admitted CPU; local IRQ
masking or an SGI acknowledgment is insufficient. Startup joins validate the
shared root/control regime and flush inherited translations before application
work. Existing owner quiescence/pins remain necessary: TLBI does not authorize
racing application accesses. Failed publication retains poison/quarantine; no
page-table reclamation is introduced. See stage2-complete-gate.json for per-CPU
revoked-view faults. ADR0115–0118 are accepted for their documented ARM/KVM
scope; see [the acceptance record](../tests/runtime-performance/smp/ACCEPTANCE.md).
Owned native HTTP failure isolation does not generalize to arbitrary foreign or
masked panics. Console contention was independently closed in stage4-console.json.

Status: implemented; focused numeric tests and native display/Google integration
pass. Full application measurement run.zCsHK5ah completes28.42, below Linux30.49. This does not establish Linux performance parity.

Large exact-size anonymous views can use ARM2MiB leaves without changing their
ownership or POSIX interface. The native frame adapter prefers512-page physical
alignment for sufficiently large views, falling back on allocation/metadata
pressure. ARM reserves matching virtual alignment when possible, with exact
size and reusable alignment gaps. No extra physical memory is rounded in.

Runtime block selection is separate from immutable bootstrap block policy.
The generic owned-table encoder defaults off; ARM permits Normal RO/RW blocks.
Only a vacant aligned L2 entry spanning512 requested pages is eligible. Retained
L3 tables stay reachable and use ordinary pages; there is no promotion, splitting,
page-table reclamation or implicit permission widening.

The owner partitions operations into fixed512-page chunks. Its520-entry journal
also accommodates an entire base-page fallback plus ancestors. x86 retains256
entries and its existing248-page chunks. Planned leaf spans use two bytes per
journal entry. Existing stack admission remains; actual linked stack use and
native display/Google execution pass. Linked display prepare/extend frames are
about40KiB, change callback about20KiB, under the retained bootstrap budget.

Whole-view protection/removal follows actual original leaf granularity. Exact
manifest ownership, effective permissions, physical identity, full-span geometry,
sorted expected-word journal and readback precede metadata commitment. Actual
RO/RW block counts are maintained and agree with full diagnostic inspection.
Failure after attempted publication poisons the owner and quarantines backing.
ARM still breaks descriptors, completes all-level TLBI, publishes replacements,
and completes TLBI before any reuse. No new publication authority is introduced.

The guest smoke adds two real block interiors, retained L3 fallback and one trailing page, checks
translated RW/RO/RW accesses, descriptor reports, retained backing and retirement.
Its one extra unsafe block is limited to exact owned volatile accesses; architecture
selection remains behind the architecture interface. The first source-policy
failure from misplaced architecture cfgs is retained separately from correction.

OS/interface-only: all74 Ladybird/dependency archives and the official benchmark
remain byte-identical. No VM RAM/hugepage policy is changed. Guest large mappings
and host stage-two backing are distinct; the latter remains a comparison confound.

Initial guest tests incorrectly expected promotion of the earlier retained L3
table; failures run.QAItiDOj and run.CL59Zza7 remain separate. Corrected
run.ujP8utBK passes actual display/mixed-mapping checks. run.CBenmqJo additionally
passes large allocator/interface checks and genuine Google search/scrolling.
