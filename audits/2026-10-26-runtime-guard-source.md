# Runtime guard and reserved work queue — independent source review

Date: 2026-10-26. Verdict: no concrete source blocker found within the requested scope and documented unsafe caller contracts. This is source-review acceptance only, not guest/runtime acceptance or acceptance of the separately pending full uACPI Host backend. Existing timer acceptance at `a2517f0` is unchanged.

Only this audit was written. No builds, tests, VMs, agents or commits were run. Saved Spark3 sources, logs and ELF metadata/symbols were inspected read-only over SSH.

## Runtime ownership and transition

Reviewed both `arch/*/runtime.rs`, both `irq_boot.rs` extractions, `tests/architecture/src/runtime_tests.rs`, ADR0022, and the relevant existing Active/controller paths.

- `Prepared` retains the actual tested controller, clock and timer binding. The smoke wrapper calls the same preparation path; the extraction preserves discovery, one-shot claims, mapping validation, timer exercise, cancellation and source masking. Controller MMIO owners remain permanently retained through their existing `ManuallyDrop` fields. Runtime's permanent resource lifetime and sole-CPU requirements remain explicit unsafe initialization obligations; its CPU marker prevents Send/Sync.
- Fatal state is captured before preparation, and IRQ state after it. Preparation maps through the original Active verifier before installing IRQ vectors, so successful initialization does not authenticate an arbitrary caller-supplied descriptor. The private boundary has no pointer-adoption constructor. X86 retains exact IDTR base/limit plus GDTR, segments/TR and control state; ARM retains VBAR, SPSel and memory control state.
- Mapping entry masks locally and verifies the captured IRQ state and Active roots before installing the captured fatal vectors. Active's original validation and publication paths are called unchanged. Both memory files have no diff against `a2517f0`; original cache, backing, fault-resource and root checks remain authoritative, including x86 MTRR validation. Runtime does not replace roots or reconfigure cache controls.
- The Drop guard checks fatal state, reinstalls and checks the captured IRQ state, then drops its mask field. This ordering covers normal return, returned extension errors and Rust unwinding through the guard. Early entry rejection drops the local mask without changing vectors. Unexpected restoration state halts while masked. X86 preserves incoming IF; ARM uses full DAIF masking and restores saved DAIF, with ISB around VBAR/mask changes. ARM comparisons occur while masked, matching the bootstrap captures. This is source reasoning about Drop, not an exercised unwind claim; aborting panics do not unwind.
- Returned underlying extension errors poison Runtime. Entry/check errors leave it unchanged, but the unsafe extension contract explicitly prohibits retry/resumption on **any** error. Permanent retention and fail-closed handling remain caller obligations.
- Port claims retain an owner under an explicit unsafe exclusive-resource contract. Bounds reject empty/wrapping extents and checked offset-plus-width overflow; unaligned accesses within the claimed extent are allowed. X86 uses actual byte/word/dword IN/OUT instructions. ARM returns Unsupported. There is no safe numeric claim constructor or fabricated successful I/O.

## Reserved work ownership

Reviewed `kernel/platform/src/work.rs`, its module export and `kernel/platform/tests/work.rs`.

The fixed slot array reserves capacity before enqueue. Enqueue only moves owned work and updates FIFO indices; it performs no allocation. Duplicate-pending and invalid-ID failures return `(Error, W)` without consuming the submitted work. Pending reservations cannot be released. Dequeue removes both the work and FIFO linkage before returning ownership, so the caller can release/reuse the reservation or reschedule while the dequeued item remains independently owned; the queue retains no callback borrow to touch after execution.

IDs increase monotonically within each queue and stop at exhaustion rather than wrap/reuse. Released IDs cannot address a replacement reservation. As documented, these are queue-local IDs, not cross-queue capabilities. Zero capacity is handled. No concrete ownership, stale-ID or FIFO defect found. The five tests cover FIFO/capacity, duplicate ownership return, release/reuse after dequeue, transitive rescheduling, and zero-capacity/invalid resolution. They model the self-free ownership sequence rather than executing an integrated Host callback dispatcher.

## Saved evidence and exact scope

Spark3 `/tmp/aluminos-runtime-20261026`: SHA-256 matches this checkout for both runtime files, both irq_boot files, both memory files, runtime_tests.rs and ADR0022. `/tmp/runtime-red.log` records the missing ARM runtime module failure; `/tmp/runtime-host.log` records both production predicate tests passing. `/tmp/runtime-arm.log` and `/tmp/runtime-x86.log` record successful release builds. The saved fixture registers Runtime, initializes it, performs a post-handoff owned RAM extension, restores a mask token and retains binding/I/O function pointers without inventing a port claim. Both saved target executables have the expected ELF architecture; their symbol tables retain runtime binding/I/O/check implementations and MappingGuard drop glue. This establishes saved source/link evidence, not execution of privileged behavior or signed build provenance.

Spark3 `/home/crab/Projects/AluminOS-runs/work.HmhZk12K`: source, tests and platform lib.rs hashes match this checkout. `red.log` records the missing work-module import; `green.log` records all five tests passing; `arm.log` and `x86.log` each record a successful platform check.

Source inspection confirms the proposed unsafe-token counts: irq_boot **9 each**, ARM runtime **14**, x86 runtime **16**, runtime tests **0**, work source **0**, work tests **0**. No policy checker was run. The checkout still has irq_boot budgets of 7, lacks the new file budget entries, and does not yet register runtime in either architecture module or runtime_tests in the architecture test root. The saved fixture supplies those module registrations. Thus these are reviewed proposed budgets and isolated verification evidence, not a claim that repository integration or policy acceptance is complete.

No new guest evidence was supplied or executed. Enabled/masked transition entry, actual RAM/MMIO readback, unchanged roots, restored interrupt delivery/mask state and display acceptance remain parent-owned runtime gates as ADR0022 states. Full Host synchronization, dispatch and lifecycle integration remain separately pending.
