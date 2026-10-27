# ADR0099 — Exclusive incremental page-table transactions

Status: implementation and verification in progress. Target is Linux-level
mapping and genuine browser performance, not a fixed percentage improvement.

ADR0098's full-inspection runtime still costs milliseconds for tiny requests.
The actual ARM runtime owns one permanent private contiguous table arena and an
immutable encoder. It has no process creation or concurrent page-table writers;
hardware AF/dirty mutation is disabled by its exact TCR contract. Re-validating
that entire arena and copying its whole manifest for each mutation discards this
ownership advantage.

OwnedTables is a separate explicitly trusted API. Unsafe admission performs a
full actual-tree audit and validates every arena identity, including unused slots.
It accepts only contiguous by-ID arena pages, retaining base/capacity rather than
P-sized identity caches. Its lifetime contract requires faithful stable store and
encoder, permanent exclusive backing, no exposed aliases and no hardware mutation.
Generic safe TableStore/TableEncoder implementations remain untrusted and retain
the old defensive APIs. No flag silently disables their validation.

Each plan borrows the owner mutably and holds W bounded sorted descriptor writes;
it does not copy the owner/manifest. Geometry, alias policy, exact old mapping,
path context, expected old leaves and effective new permissions are checked.
New tables are a fresh contiguous suffix, initialized and fully read back before
parent publication. No new shared/cyclic topology is created. The caller's unsafe
publication callback may write only the listed reachable entries with completed
architecture maintenance. Changed entries and affected paths are read back after
publication; every new page's slots are checked. Failures after attempted stores
poison the owner. Metadata commits only after completed readback; backing is never
reclaimed on failure. Empty tables remain retained for reuse.

ARM preserves actual root/control checks and its existing break-before-make/TLBI
sequence. Exact owned mapping handles still authorize protection/retirement; all
chunks and guards must be absent before returning VA and physical backing. Full
audits remain explicit diagnostics and are used by existing fault-probe checks.
Table/leaf counts are updated exactly; canonical-run count denotes the last full
audit rather than a fictional incremental recomputation. x86 keeps its original
runtime implementation; shared numeric validation refactoring preserves behavior.

New unsafe boundary: two function declarations (admit/publish) in owned.rs; one
ARM admission block. Test helpers have two explicit unsafe simulation blocks.
Independent review and Spark3 focused tests/real guest evidence are required.
No reduced browser semantics, benchmark substitutions, timeout tuning, or result
fabrication is permitted. Subsequent decisions follow mapping and actual browser
measurements, including remaining allocation, translation and scheduling costs.

The first incremental matrix (run.SAbBNcXi) passed and beats the retained Linux
end-to-end medians for 1MiB/16MiB, but small mappings remain slower. Runtime state
checks formerly repeated ID_AA64MMFR0/3 reads at every guard/control observation.
Linux6.8 arch/arm64/kvm/sys_regs.c routes these reads through access_id_reg (and
rejects guest writes); they are fixed CPU capabilities, not mutable EL1 controls.
Runtime captures now reuse admitted feature identity under the existing sole-PE,
no-migration/stable-EL2 contract. Actual CurrentEL/TCR/SCTLR/MAIR/TTBRs/VBAR/DAIF/SP
and runtime SPSel are still observed at every original check. Boot and explicit
fault diagnostics keep full feature reads. This does not cache mutable roots.

Frames::allocate already zeroes every byte before returning its exclusive Pages.
Anonymous and aligned personality paths no longer zero the same allocation a
second time. Both retain eager zero semantics; no zeroing is deferred or omitted.

The capability-retention matrix (run.IwlrDZGa) leaves small allocations behind
Linux. Small ARM mutations now invalidate their VA range with VAAE1IS (all ASIDs,
all levels), including walk caches, instead of evicting the entire shared OS and
browser TLB. Up to16 4KiB pages use per-VA operations; larger transactions keep
VMALLE1IS. Both use DSB ISHST before and DSB ISH/ISB after, including failed
publication, and both phases of protection/removal retain the existing ordering.
No TTL hint, ASID-only invalidation, optional range opcode, or omitted flush.
Linux6.8 tlbflush.h documents the operand encoding and uses VAAE1IS in
__flush_tlb_kernel_pgtable for walk caches; its leaf-only kernel-range loop uses
VAALE1IS. This implementation deliberately invalidates all levels.
One new private maintenance unsafe block raises ARM memory's exact budget to16.
The crossover is provisional pending actual matrix results, not claimed optimal.
