# Component unwind source review — 2026-10-26

Disposition: runtime blocker; no component-runtime acceptance and no whole-goal approval. M1 remains red. `HACKS.md` retains BOOT-ABORT with inclusive M1 expiry, unchanged. The exact unsafe ceilings below are approved for the reviewed source, independently of runtime acceptance.

## Blocking evidence and narrow investigation

The parent reports that both first normal guests emit `COMPONENT FATAL unwind-returned` followed by `TEST FAIL`:

- ARM, Spark 3: `run.zcMII4pb/target/xtask/logs/run-1793018941996449859-2287637`.
- x86, Spark 2: `run.W96JWsWR/target/xtask/logs/run-1793018965688785871-1674603`.

These are parent-supplied observations, not guest runs or logs independently retrieved by this review. They disprove successful catch/restart for those images. The handler reaches this fatal branch only after `begin_panic` / `_Unwind_RaiseException` returns. Its return code is currently discarded, so the marker alone cannot distinguish missing FDE/end-of-stack, phase-one DWARF/personality failure, or phase-two failure. It is not evidence of the deliberate destructor-double-panic path.

The parent's subsequent saved-ELF inspection supplies stronger cause evidence: x86 `__eh_frame` begins with valid CIE/FDE bytes, but the image has no `rust_eh_personality` symbol, and `catch_unwind` at `ffffffff80002080` disassembles to only push-rax / call-closure / int3. This strongly supports abort code generation without an effective catch landing pad despite the Cargo profile's unwind setting. The apparent target-default-abort/profile interaction is the leading explanation; this review has not independently inspected that remote ELF. The earlier static-FDE layout suspicion was only a hypothesis and is not an established defect.

The narrow fix is now present in the local `.cargo/config.toml`: both native target rustflags explicitly include `-C panic=unwind` alongside forced unwind tables. This is an appropriate source correction for the reported code-generation evidence and does not change unsafe sites or budgets. Acceptance still requires compiler/build-command and saved-ELF evidence that the rebuilt images contain the native personality and effective catch/cleanup landing pads, followed by actual guest evidence. Frame readability and valid initial CIE/FDE bytes alone cannot prove exception handling. No runtime acceptance follows from the flag edit.

## Source findings

- The private, monomorphic catch creates a `RamFilesystem` inside the closure and moves it through `nested` and `innermost`. Its BTreeMap, owned String keys and file Vec are real shared-heap allocations. No borrowed mutable filesystem survives catch and no counter substitutes for deallocation. Safe filesystem source forbids unsafe code.
- Outer, middle and inner guards each increment the observation cell during cleanup. The normal path requires exactly three drops. The exception wrapper is reclaimed by the vendor catch bridge and the owned formatted payload is dropped before heap measurement. `used_bytes` counts live bitmap units under the allocator lock. Both immediate post-catch and post-fresh-CRUD measurements must equal the pre-catch baseline.
- Two cycles run in one `smoke` invocation. Each requires catch, three drops, fresh CRUD and an independent sentinel read before its evidence line. The final restart marker follows both cycles. This establishes the intended trusted boot demonstration if it runs; it is not general fault isolation or a loader/supervisor implementation.
- Scoped fatal-context use is sound within the stated single-CPU, non-reentrant boot contract. The context remains on the catch caller's stack, the console is exclusively borrowed and inaccessible to component code, and neither is moved/reused while the raw pointer is installed. Scope exit clears the pointer; fatal atomically takes it before creating mutable references and never returns. No public raw-hook registration or arbitrary callback extends that contract.
- `PANICKING` is set before panic formatting/allocation and remains set throughout cleanup and payload disposal. `FatalDrop` therefore takes the recursive-panic fatal branch before another exception allocation. The sink emits FAIL, drains the bounded console and requests board failure exit. Missing context halts. Corrupt unwind metadata, foreign exceptions and IRQ/SMP remain outside this reviewed contract.
- Both linkers retain EH frames and LSDA inside page-aligned read-only/NX image coverage, with text-only lookup bounds and an explicit terminator. Boot image-section construction includes this rodata range in owned mappings. This approves mapping intent; it does not establish successful runtime unwinding.
- Both profiles request unwind; corrected target flags explicitly request panic=unwind and force tables; the actual xtask build rebuilds core/alloc with `-Zbuild-std=core,alloc -Zbuild-std-features=`. x86 initializes CR0.EM/TS, CR4.OSFXSR, x87 and MXCSR after owned takeover without global SSE compiler flags. No component unwind is intended to cross kernel_main's C ABI.

## Exact unsafe approval and vendor boundary

Using the repository comment/string masker for a source inventory (not running the policy suite), the observed counts exactly match ADR 0009 and the parent's staged ceilings:

| File | Observed / approved ceiling |
| --- | ---: |
| kernel/src/main.rs | 18 |
| kernel/src/component_runtime.rs | 2 |
| kernel/src/heap.rs | 6 |
| arch/x86_64/unwind.rs | 2 |
| arch/x86_64/mod.rs | 6 |
| kernel/build.rs | 0 |

Approval covers these exact sites and the stated contracts, not spare unsafe capacity. A source fix changing these sites needs review.

Compared every vendor file against the existing `/tmp/aluminos-unwinding-0.2.10.crate`: no missing or extra files; only `src/util.rs` differs, exactly `core::intrinsics::abort()` to `abort_immediate()`. The archive SHA-256 is `4b134ada16dda9e435abe2a6d76a01d497bc60707357845a15f9b0ed42dc88ce`, matching README. Archive VCS metadata matches registered revision `0e2de8fb536b1ca42066024609f58d708cf80e69`; licenses are retained. Exact package version, local patch, explicit features and vendor quarantine agree. This verifies the local archive/pin relationship, not a fresh remote tag lookup. Vendor unsafe remains its explicit third-party trust boundary.

## Harness assessment

No false-positive path identified in the composed current runner for these failures. Nine immutable cases include ComponentFatal with its own feature and expected FAIL. Feature selection excludes memory probes and test-fail from the fatal image. Existing lifecycle classification still requires the unique expected terminal marker, matching board exit, no timeout, and ARM guest-shutdown evidence. Filesystem/takeover verification precedes component acceptance.

The normal component parser requires exactly one begin, ordered cycles 1/2 with caught=1, drops=3, equal before/after and cross-cycle baselines, fresh=1, sentinel=1, and one final restart marker. Fatal requires exactly begin then recursive-panic, one FAIL, and no cycle/restart markers. Thus the observed `unwind-returned` fails both normal and fatal acceptance. The Python script is a behavior verifier, not a standalone terminal/lifecycle classifier; the caller supplies that check, including the legitimate normal-unwind-plus-deliberate-FAIL case.

A failed host check is retained in `host_result`, recorded, and returned even if every guest succeeds; an earlier guest/build error also returns failure. Continuing diagnostics cannot turn BOOT-ABORT policy failure into success. The runner still stops at its first guest error, so this does not promise a complete matrix after guest failures. The preexisting `result.txt` records lifecycle classification before Python verification; it is not sufficient evidence by itself—require full runner success and component records.

No tests, builds, VM reruns or implementation changes were performed. Earlier compile/link and ELF-layout success are documented implementation evidence only. The narrow flag correction has been source-reviewed; required next evidence remains corrected compiler/ELF proof followed by actual same-boot two-cycle success and destructor-fatal proof on both architectures. Do not retire BOOT-ABORT or approve M1 from this audit.
