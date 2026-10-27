# Native copy focused review — 2026-10-27

Scope: ADR0100, scalar copy source/provenance/wrapper, early entry check,
memory-primitives harness, benchmark_guarded_mapping, and wiring before foreign
startup. Prior mapping reviews were not repeated. No builds, tests, remote
execution, implementation edits, or delegation. Only this audit was written.

## Blocking finding

- **P1 — unsafe budget is exceeded.** `unsafe_budget.toml:397` permits five
  keywords for `kernel/src/memory_primitives.rs`, but the repository's
  `scripts/arch-check.py` masking/counting rule observes **six**: the unsafe
  function-pointer type at line 8, extern block at line 9, and execution blocks
  at lines 22, 30, 39, and 126. The type alias was omitted from the documented
  count (`tests/mapping-performance/memory-primitives/README.md:49`). This will
  fail the source-policy check even though guest correctness passed. Record
  six accurately; no new unsafe operation is needed to resolve it.

## Nonblocking corrections

- `unsafe_budget.toml:396` gives `arch/aarch64/memory_ops.rs` a budget of one;
  its actual unsafe-keyword count is **zero**. `global_asm!` needs manual
  architectural review but is not an unsafe keyword under this policy.
- `tests/mapping-performance/memory-primitives/README.md:6` still says there
  are no production overrides, despite `arch/aarch64/memory_ops.rs:8` defining
  strong memcpy/memmove aliases. Lines 23–26 describe a copy_within oracle and
  deny faulting guards; current code uses an explicit saved-source byte oracle
  and adds exact start/end guarded disjoint cases. Update the documentation to
  distinguish the historical private guest from the current production source.
  After overrides, all three harness names intentionally resolve to the same
  algorithm; rerunning this source cannot reproduce candidate-versus-old gains.

## Source, ABI, and entry review

- All four provenance SHA256 values match local bytes. The three retained
  upstream files were fetched read-only from the exact pinned GitHub revision
  and compared byte for byte: memcpy.S, asmdefs.h, and LICENSE match commit
  `f5205d212ac67727689176b7fcfaef7864d898a5`. Source copyright/SPDX notices and
  the complete offered MIT/Apache license are retained. MIT selection is explicit.
- A preprocessing-only invocation of local Clang 23.1.3 with the recorded
  target/defines produced exactly the same 602 whitespace-separated tokens as
  candidate.s. This independently supports mechanical preprocessing and exact
  algorithm preservation; it does not attest the recorded remote Clang 19.1.1
  binary hash or rerun that compiler. No assembly or build was performed.
- Manual inspection: only x0–x17/w-register counterparts and flags are used.
  x0 remains the original destination, returned on all paths. No x18, preserved
  GPRs, SIMD/SVE, stack, calls, sysregs, DC ZVA, or runtime dependencies. BTI is
  a hint. Both overlap directions and self-copy follow the upstream algorithm;
  small/medium paths preload the bytes needed before conflicting stores.
- The wrapper starts a dedicated executable section before including candidate.s.
  All three leading alias labels are at section offset zero; the following
  `.align 6` requests 64-byte section alignment without separating the labels.
  `.global`/`.set` provide strong C memcpy/memmove aliases to the intended common
  implementation. Final linked strong-symbol resolution and code readback remain
  the parent's responsibility; source declarations alone do not prove resolution.
- `arch/aarch64/mod.rs:12` checks EL1 before reading SCTLR_EL1; lines 17–18
  reject A=1 into the assembly WFE loop before any BL into Rust. SCTLR is not
  modified. The premise is Normal RAM with valid ordinary C extents, not arbitrary
  device addresses. Retained Limine 12.9.4 source in
  `target/remote-evidence/spark-2/input-handoff-focused/provenance/limine.tar.gz`
  corroborates the early premise: common/protos/limine.c:320 sets M and leaves A
  clear, line 334 sets MAIR slot zero to 0xff Normal WB; common/mm/vmm.c:297
  selects PT_FLAG_WB (slot zero) for ordinary mappings, and limine.c:1855
  allocates the stack before the EL1 handoff at line 2310. This is the supported
  loader contract, not a new general memory-type validator in _start.
- UART MMIO remains read_volatile/write_volatile with barriers at
  arch/aarch64/mod.rs:99/108. ACPI memory access remains width-specific volatile
  at kernel/src/acpi_host.rs:1347–1350 and 1360–1363. No reviewed change reroutes
  those accesses through memcpy or changes Device mappings.

## Harness and retained evidence

- The closest existing publication path is reused by
  personality_backend.rs:441–445: admitted VM, IRQ mask, bounded initialized frame
  allocation, and publish_view_layout with Guarded. Its mapping implementation
  was already reviewed elsewhere and was not re-reviewed here.
- MappingLease's exclusive live-backing contract supports view's mutable borrow;
  the returned slice lifetime is tied to that lease borrow. Both mappings stay
  alive throughout raw pointer use, and views end before explicit release.
  Safe disjoint slices cover copy calls; overlap uses raw pointers derived from
  one exclusive buffer. All actual offsets/lengths fit CHECK or MAX+8192.
- The saved-source byte-loop oracle uses black_box indices, avoiding dependence
  on a copy primitive for the expected copy operation. Complete small destination
  windows check canaries; source is checked unchanged. Both overlap directions,
  zero length, and self-copy are covered. Guard cases at memory_primitives.rs:95
  test exact starts and ends of disjoint ranges through 16 KiB, including zero
  bytes at a one-past-end pointer. These do not independently exercise backward
  overlap directly against a guard page; no broader coverage is claimed here.
- Timing uses black_box function pointers and arguments, actual C ABI calls,
  retained disjoint ranges, three warmups and 21 measured trials. Allocation,
  logging, correctness comparisons and canary scans are outside the clock pair.
  Timer and indirect-call overhead are included; repeated regions are not a
  cold-cache bandwidth experiment. Final machine-code indirect-call inspection
  remains with the parent.
- browser_guest.rs:353 masks the owner while running the harness at line 358;
  TLS publication, constructors, and foreign entry follow at lines 368–376.
  The benchmark branch exits before those foreign startup operations.
- Read-only inspection of the retained run.mqRCCOqX serial log found **1296**
  memory-primitives JSON records: 432 per implementation, 1134 measured and 162
  warmups. MEMORY-PRIMITIVES PASS, MAPPING-BENCHMARK PASS and TEST PASS are present.
  The preserved result.txt still records guest exit 0 without timeout and
  `Err("incomplete mapping trial matrix")` from the original wrapper. This audit
  did not replay the pending classifier or claim that wrapper acceptance passed.

Parent-owned outstanding gates: classifier replay, final production ELF symbol
and instruction verification, and full unmodified Speedometer verification.
No additional source-level algorithm, ABI, or lifetime blocker was found within
this focused scope.
