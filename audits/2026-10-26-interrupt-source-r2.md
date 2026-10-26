# Interrupt source review R2 — B1 — 2026-10-26

Disposition: **B1 resolved. Approve the shared platform's exact unsafe ceiling of 20 under the existing ownership and sole-CPU contracts. No activation or whole-goal acceptance.**

This is a fresh, narrow re-review of B1 in [the original source audit](2026-10-26-interrupt-source.md). Reviewed the shared table token, ARM ITS validation and publication path, focused test source and ADR-0019's B1 evidence report. New `irq_boot` files and their documentation/integration are excluded. Only this audit was written; no builds, tests, VMs, agents or commits were run. Unsafe counting used only the existing policy script's `code_only` masking function, not its checker.

## Blocker resolution

- `kernel/platform/src/lib.rs:163` preserves nonempty length and checked VA/physical end arithmetic. `TableMemory::new` invokes that predicate and retains its unsafe backing, mapping, coherency and ownership obligations. The constructor no longer imposes the ITS alignment, allocation-size or address-width policy. The numeric `virtual_base` accessor exposes no reference or mutable slice.
- `arch/aarch64/interrupt.rs:381` combines the shared extent predicate with all displaced constraints: 64 KiB VA alignment, 64 KiB PA alignment, length divisible by 64 KiB and checked physical end at or below 2^48. The exact upper boundary remains accepted; empty, overflowing, misaligned and above-bound extents remain rejected for ITS use. No B1 check was lost.
- `Its::initialize` retains both register and memory owners in `ManuallyDrop` at lines 406–407, then checks **commands, devices, collections, ITT, properties and pending** at lines 418–429. Failure returns `InvalidResource`. This loop precedes the first hardware read at line 432, all six buffer clears at lines 464–469, and subsequent BASER, CBASER, redistributor and command publication. There is no path through this initializer that publishes a B1-invalid buffer. Existing hardware-dependent capacity/format checks and permanent retention on later failure remain in place.
- Relaxing generic base alignment required checking the actual destination of `TableMemory::write64`. Lines 224–232 now check `offset + 8` without overflow, constrain it to the retained extent and require the final pointer to be aligned before the volatile store. This preserves access safety for the newly admitted byte-aligned generic allocations; `zero` and `write8` require only byte alignment. No additional unsafe site is introduced.

No remaining blocker was found within this B1 scope.

## Unsafe approval

Independent masked source counts confirm:

| File | Observed | Approved ceiling |
| --- | ---: | ---: |
| `kernel/platform/src/lib.rs` | 20 | 20 |
| `arch/aarch64/interrupt.rs` | 31 | 31 |
| `arch/aarch64/time.rs` | 6 | 6 |
| `arch/x86_64/interrupt.rs` | 32 | 32 |
| `arch/x86_64/time.rs` | 6 | 6 |
| `tests/architecture/src/interrupt_tests.rs` | 0 | 0 |

The shared approval withheld solely for B1 is now granted: the retained-memory and volatile-access mechanisms keep their bounds/alignment checks and documented caller obligations, while the ITS-specific policy executes in ARM before use. Architecture ceilings retain the original audit's approval and scope, with no spare capacity or approval for unrelated additions. ARM time and both x86 files match the original audit's hashes. No policy file was edited.

## Evidence and limits

ADR-0019 reports `spark-3:/home/crab/Projects/AluminOS-runs/irq-b1.ZT987rCh`: one behavioral failure among three focused tests before correction, followed by all three passing after correction (eight unrelated tests filtered out). Inspection of the current test source confirms coverage of generic small/unaligned/above-48-bit extents, empty/overflowing ranges, ARM rejection boundaries including exact 2^48-end acceptance, and the six-buffer validation structure. The publication-order test is a source-string check; the ordering conclusion above also follows from direct inspection of the initializer.

The remote logs were not independently retrieved or rerun. Locally computed SHA-256 identities match the corrected sources recorded in ADR-0019:

```text
kernel/platform/src/lib.rs b8381d1a697d2f9778b096b48e032745d7f4cc08a6a0226fcced268625832985
arch/aarch64/interrupt.rs 5842a82b5020ef491049f8fd01035c1b965ff0f4b5f7f732a56187100f7c9fe4
tests/architecture/src/interrupt_tests.rs daff77b6e2ea4ddd79cf473670d2014106e170b2cf2fce5a075ee5fe50a1378c
```

Earlier freestanding link evidence applies to the pre-B1 revision; this review does not claim a new link or hardware execution. Parent-owned mapping/DMA integration, guest IRQ/timer/MSI-X/LPI acceptance and production uACPI readiness remain outside this approval.
