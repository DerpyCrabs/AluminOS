# Native x86 thread runtime acceptance — 2026-10-26

Disposition: **PASS for the retained finite, cooperative, single-CPU x86 native-thread smoke; no blocking finding in this scope.** This closes the guest-runtime gate of `2026-10-26-native-thread-source.md`, with the narrow final test relocation/destructor-test changes approved by `2026-10-26-text-bitmap-net-source.md`. It does not close the whole goal or accept subsequent source changes.

Only this audit was written. No builds, tests, policy-checker runs, VMs, agents or implementation edits were performed. Review used retained local evidence, read-only SSH inspection of the frozen remote source and final ELF, hashing, disassembly and inspection of the existing PNG. No runtime rerun was needed.

## Retained invocation and identity

Local evidence root: `target/remote-evidence/spark-2/threads.1iGKvB/`. Invocation: `logs/run-1793041885717747012-1993242/`; guest directory: `x86_64-threads-1793041897927385035-1993242/` beneath it. The corresponding remote invocation is `spark-2:/home/crab/Projects/AluminOS-runs/threads.1iGKvB/target/xtask/logs/run-1793041885717747012-1993242/`.

`process-result.txt` retains the parent's session 88657 exit-code-0 report for `cargo xtask test --target x86_64 --case threads`. Independently inspected `host-result.txt` is `Ok(())`; `threads-guest.log` ends with successful serial/case verification, including the actual `scripts/test-threads.py` invocation. Guest `result.txt` records `Ok(Pass)`, exit `Some(0)`, timeout=false. Thus this invocation has both host and guest success evidence; the session report is identified as parent-recorded rather than a process re-observed by this reviewer.

Invocation and guest source manifests are byte-identical, SHA-256 `1b87dd477860f72b5093f5489b101d05db3492ba96007059fa479756b1a4314f`. Independently hashing all 626 manifest-listed remote frozen files found zero mismatches. The saved build command uses that invocation's `source/`, release `x86_64-unknown-none`, and `test-threads`. The final build ELF and actual FAT `kernel` both hash to the recorded `image.sha256` identity:

```text
8b057a772b7a5f4613eb8875f4e4ec51090aaf920bd592979d2be1c7b5788f83
```

The QEMU command mounts that FAT directory read-only and runs x86 Q35 under TCG with one CPU. Spark2's aarch64 host/toolchain identity does not turn this into an ARM guest or hosted scheduler model.

Frozen scheduler lib, thread runtime, smoke, component runtime and serial parser hashes exactly match the native-thread source audit. Arch context and scheduler tests match the later text/bitmap/net audit's final identities. Exact approved counts remain unchanged; no extra allowance is granted. `threads-policy-green.log` records `arch-check: bootstrap source policy passed (not a runtime architecture audit)`; this is saved policy evidence, not a new checker run or broader approval.

## Actual assembly and backing lifetime

The retained generated scheduler `backend.rs` points into this frozen source's `arch/x86_64/context.rs`. Final ELF disassembly shows `aluminos_context_switch_x86` at `ffffffff800017c0`: saved/restored rsp and SysV callee-saved registers, IA32_FS_BASE RDMSR/WRMSR, STMXCSR/LDMXCSR and FNSTCW/FLDCW, then `ret`. Its trampoline at `ffffffff80001824` passes r12 and calls r13. Real calls to the switch exist in dispatcher run (`ffffffff80010ee8`), suspend (`ffffffff80011be3`), join (`ffffffff800273df`) and wait (`ffffffff80027684`). Kernel main calls the actual smoke at `ffffffff8003390d`. This is an executed native path supported by the serial evidence, not merely an unused assembly symbol or model result.

Both task closures contain three calls each to the final `probe` at `ffffffff8001af70`; it actually reads IA32_FS_BASE, dereferences `fs:[0]`, reads MXCSR/x87 controls, compares them and increments the evidence cells only after successful checks.

Frozen source retains two authentic 16-page (64 KiB), unguarded PageStack leases and two separate initialized one-page ProbeTls leases. Pages retain FrameLease ownership and borrow the real Frames pool; FrameOwner retains the active mappings. Allocation slice borrows end before their owners move into the scheduler. Dispatcher cells/token and Frames outlive all task use. The pinned scheduler and boxed slots keep saved-context addresses stable; short Core/Slot/Task borrows end before switches. The separate closure call borrow ends before publishing Exited. Captures are references and the join handle, without allocating destructors. Unexpected liveness outcomes terminate instead of returning and dropping borrowed live state.

In final `try_join`, the exited slot is removed before releasing the short state access. At `ffffffff80011e3b` the actual Host mask is acquired, slot drop glue is called at `ffffffff80011e59`, the slot box is freed, and Host restoration follows at `ffffffff80011e78`. Both Counted owner drop paths increment their counter and call actual FrameLease drop glue before heap deallocation; the frozen lease destructor releases/coalesces its occupied pool entry. The count alone would not prove release, but these retained source and ELF paths establish what was destroyed. A is reclaimed by B after A exits; B is reclaimed on the dispatcher. Setup and final scheduler destruction also retain the reviewed allocation masks. No departed stack is reclaimed while executing on it.

The recorded heap is `f9051974b9aa6be4337419f59b331bd791fdb30cc5a16d134c5d97545d9c1386`, the image-backed bootstrap bitmap allocator inspected here. Current local heap hash was `ba4d1e5f33997003089c855c2c08cedc5835d5b925cfe2dd8f66887ae52290f6` at review time and differs. No acceptance is transferred to that concurrent heap work.

## Finite runtime outcome and surviving display

Serial contains exactly one complete record:

```text
AluminOS: THREADS threads=2 yields=2 parks=2 wakes=1 joins=2 reclaimed=4 tls=6 fp=6 restored=true
```

It precedes the unique `DISPLAY ready width=1024 height=768` and `TEST PASS` lines, without thread failure diagnostics. Source tracing retains six dispatches within the budget of eight: both tasks yield, A condition-parks, B wakes A and join-parks, A exits, B joins A and exits, then the dispatcher joins B. Parks includes condition and join parking; wakes counts the explicit condition wake. These fixed event totals describe this checked deterministic path, not general event instrumentation. Success also gates progress=15, restored dispatcher identity and FS/FP state. FP evidence covers control state, not arbitrary SIMD/vector data.

QMP records acknowledged `cont`, acknowledged `screendump`, then `quit`, `SHUTDOWN` reason `host-qmp-quit`, and the matching quit response. Result evidence rejects timeout and records no rejected lifecycle event. `display-check.txt` records seven exact RGB samples at 1024×768. The PPM hash matches `display.sha256`: `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`. Existing PNG pixels match the PPM exactly after RGB decoding. Independent visual inspection shows the expected two overlapping light window bodies with blue/green title bars on a dark background. This establishes retained scanout and clean host quit after the smoke; it does not establish interactive input behavior.

## Failures and limits preserved

No runtime failure is evidenced for this retained threads invocation. Read-only review encountered a missing remote `rg` and an initially incorrect generated-backend glob; fallback inspection resolved both, without executing tests or changing artifacts.

The unrelated original input aggregate failure remains a failure. As documented in `2026-10-26-input-runtime-acceptance.md`, its aggregate exit 1/host Cargo exit 101 and `immutable_cases_and_expected_verdicts` mismatch (11 versus 10; 16 passed, 1 failed, 1 ignored) are separate from its successful input guest and later host correction. This successful threads run does not relabel that original invocation.

Acceptance excludes browser/personality integration, guarded stacks, personality TLS/TCB, foreign-entry execution, per-thread unwinding/recovery, preemption, SMP, hardware/ARM guest support, stress and performance claims. It covers only the recorded bounded smoke and its retained source/ELF. **The whole goal remains open.**
