# Wiring gpu_fence

Standalone candidate for one device lifetime at a time. Rust owns allocations, translations, hardware publication, IRQ handling, event waits and physical quiescence. DerpL tracks 16 ordered timelines, 256 unique backing slots and eight output heads. The module contains no production trust blocks. The [audit](AUDIT.md) identifies the driver handoff points.

## Coordinator steps

1. Add `"gpu_fence"` to [DERPL_CRATES](../../kernel/build.rs#L276). The shared build emits both the archive and `OUT_DIR/gpu_fence_ffi.rs`. Include the generated module in [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L31) and expose owner-scoped wrappers. The only unresolved freestanding symbols are `memcpy` and the existing `derp_trap`.
2. Assign one owner to the device epoch. Keep a Rust table of backing owners indexed by tag and a per-queue translation from hardware receipts to ledger sequences. Preserve original epoch, queue and flip cookies through asynchronous callbacks. Never stamp delayed work with the current epoch. Serialize publication, callback admission and teardown on the device home. The IRQ-save lock order is timeline rank 3 then linear registry rank 2. Neither lock survives an ABI call.
3. Attach every referenced backing before hardware publication, including command storage, indirect buffers, render targets, imported aliases and video references. Keep alias and direct-registration references in Rust. Reject work if the complete set is unavailable or exceeds capacity. Measure peak live backing count before enabling a workload. Concurrent independent devices require separate registries.
4. Use only a verified in-order retirement prefix. Preserve Intel client rebasing, final cache drain, GGTT/PPGTT invalidation and IRQ service. For NVIDIA retain engine readiness as a separate producer signal and feed full FIFO retirement into the ledger. Capture the old and new surface identities before UPDATE. Forward only a matching live-surface or notifier acknowledgement. Keep desktop chain receipts independent.
5. On shutdown join producers, finish normal waits and blank the outputs. Poison admission before teardown. Stop callbacks and join fast readers. On failure retain all resources until the existing hardware reset and DMA fencing path succeeds. After bridge integration verify identical revisions on Mind and an available Spark, including host validation and ordinary shutdown. Qualify actual GPU paths on their corresponding hardware. This module has only standalone host and cross-build evidence.

## ABI protocol

All integers are unsigned. Epochs, tags, tickets, sequences, flip cookies and times are u64. Queue and head indices are usize. Zero means failure for issued identities and empty for reclaim. The generated C header lists the exact signatures.

- `gf_device_open()` issues a new nonzero epoch only at initial startup or after drain and empty registry. Epochs, tickets, flips and submission sequences refuse wrap. Tickets and flips share a serial space within one epoch.
- `gf_bo_register(epoch, tag)` takes a nonzero generational handle. The low eight bits index the pool. Reuse requires a strictly greater tag for that slot even after reopen. Reserve each physical backing once, including all its aliases. Keep a stable tag for a display surface across checkout tokens.
- `gf_submit_begin(epoch, q)` reserves one builder per queue. `gf_submit_attach_bo(epoch, q, ticket, tag)` pins immediately. Duplicate attachments are idempotent while open. A failed attachment on the current ticket blocks commit until `gf_submit_abort(epoch, q, ticket)`. Abort is legal only before publication. A close after successful attachment leaves the staged pin intact.
- `gf_submit_commit(epoch, q, ticket)` requires a nonempty batch. Its nonzero result is the queue's next contiguous software fence. Commit before the first potentially visible device operation. Hold the Rust publication gate through the doorbell and receipt mapping. Keep submissions ordered within each queue. Poison on uncertain publication. Never roll back a committed batch.
- `gf_fence_advance(epoch, q, sample)` admits only positive, nonregressing, already submitted prefixes. Equal reports are idempotent. `gf_fence_fast_poll(epoch, q, target, sample)` combines this observation with a status check. Old or zero samples leave progress unchanged. Invalid targets and future samples return zero. Preserve the hardware visibility barrier before reporting progress.
- `gf_fence_wait(epoch, q, target, spins)` performs one check plus at most 64 retries. Both poll and wait return u32 values 0 invalid, 1 pending, 2 complete, 3 lost or drained. Arm the Rust event before checking, park outside the locks on pending, then recheck on wake. Timeout never implies completion. `gf_fence_snapshot(epoch, q)` returns a 24-byte C record with u64 submitted and retired, u32 mode and bool building. Modes 0–3 mean invalid, running, lost and drained. Drained progress includes cancellation.
- `gf_scanout_present(epoch, head, tag)` requires retired producers, no builder referencing the backing and an empty pending slot. It pins the pending image and keeps the current one. Zero tag requests disable. `gf_scanout_vblank(epoch, head, flip)` atomically promotes the exact pending cookie, releasing the previous pin on that head. Other heads retain independent pins. Even disable requires acknowledgement. All submissions touching active or pending scanout are conservatively excluded, including read-only uses. An ambiguous flip requires poison and fenced recovery.
- `gf_bo_retire_request(epoch, tag)` closes admission. `gf_bo_pop_reclaim(epoch)` scans at most 256 slots round-robin and returns one tag only after every staged, render and display use ends. Pop until zero and retry after progress. Keep the popped owner through CPU joins, unmap, invalidation and any fallible backend free. Quarantine failed frees. Recycle the Rust slot only after final release.
- `gf_device_poison(epoch)` freezes admission, progress, flips and reclaim. `gf_device_drain(epoch, dma_fenced, display_stopped)` requires poison and both external attestations. It cancels outstanding work, clears pins and closes all BOs for popping. Restrict these calls to the hardware owner. The compiler cannot validate the attestations.
- `gf_idle_deadline(wake_held, wake_until, boosted, boost_until)` returns the earliest enabled nonzero expiry or zero. Preserve existing nanosecond clocks, saturating additions, in-flight veto and immediate desktop power release.

## Verification

DerpL 0.26.0 reported **417 Z3 verification conditions across 53 functions**. The contracts cover monotonic bounds, wait classification, deadline choice, staged and all-engine idle tests, scanout exclusion, latch, reclaim and drain predicates. The verifier reports some bodies with no generated conditions and indirect SDK mutex callbacks as unknown. These results establish the stated contracts under their preconditions. They do not prove all interleavings, the completeness of Rust's attachment list or hardware behavior.

All nine tests passed with sanitizers and on each Miri seed. They exercise a full 256-object batch, all timelines, concurrent submissions and reclaim, stale generations, multi-head scanout and fenced loss. All four negative cases produced their expected diagnostics. The generated public module compiled under Rust 2024 with no_std and warnings denied. An additional hosted Rust link test ran eight threads through 32,768 commits and snapshots, then verified flip, disable and reclaim.

| Freestanding release | .text | .data | .bss | Largest static frame | Largest export |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64, no SSE | 13,523 | 0 | 43,976 | 2,072 | 88 |
| aarch64 | 12,892 | 0 | 43,976 | 2,512 | 112 |

All sizes are bytes. `llvm-size -A` separates 141 bytes of read-only strings on each target. Aggregate text is 13,664 and 13,033 respectively. The largest frame belongs to the permanent registry disposer. Stack records exclude callees. Verification artifacts are under `target/derpl-verify/gpu_fence/`, including `coverage-snapshot.jsonl`, `verify-snapshot.log`, `bindings.rs`, `ffi.h`, `smoke.log` and per-target sections and stacks.

Run from this directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/../../target/derpl-verify/gpu_fence"
mkdir -p "$V/x86_64" "$V/aarch64"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for s in 1 7 42; do derp miri --test . --schedule-seed "$s" --target-dir "$V"; done
for f in compile_fail/*.derp; do
    log="$V/${f##*/}.log"
    if derp check "$f" -I . --target-dir "$V" > "$log" 2>&1; then exit 1; fi
    grep "$(grep -o 'DL[0-9]*' "$f")" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libgpu_fence.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libgpu_fence.a"
for lib in "$V"/*/libgpu_fence.a; do
    llvm-size -A "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -6
done
derp emit-h . --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.h"
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/bindings.rs"
rustc --edition 2024 --crate-type rlib -D warnings --crate-name gpu_fence_ffi --out-dir "$V" - <<EOF
#![no_std]
pub mod gpu_fence { include!("$V/bindings.rs"); }
EOF
```

## DerpL issues

- The permanent linear mutex requires a disposer. A panic-only disposer failed standalone verification. Moving a 1,024-element linear array in the destructor exceeded the 4 KiB frame limit even in a helper. The checked empty-registry disposer and 256 compact linear slots satisfy both targets. Standalone verification of `leases.derp` also passed.
- A named repeat count inside a closure initializer produced DL2006. Literal 16 works there. Decreases clauses require unsigned locals or by-value parameters, so the loops bind their constant limits locally.
- Z3 could not preserve the eight-head invariant through an auxiliary enum predicate on nested registry fields. Matching each pin directly on the borrowed array verified the absence condition.
- Scalar-only module emission inserted an unused `use super::*` and failed Rust's warnings gate. The typed progress snapshot gives the generated raw module an actual parent type to import. No generated code was patched and no warnings were suppressed.
