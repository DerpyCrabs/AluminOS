# Wiring nvidia_channel

This standalone ledger covers one retained NVIDIA device. The [audit](AUDIT.md) traces the existing Rust paths. No Rust or kernel build changes are part of this package.

## Coordinator steps

1. Add `("nvidia_channel", "kernel/src/nvidia/derpl/nvidia_channel"),` to [DERPL_CRATES](../../../../build.rs#L276). The shared build emits the archive and bindings. It maps the Rust targets to DerpL's `-elf` triples and selects `--no-sse` on x86_64.
2. Follow the [gpu_fence bridge](../../../derpl_bridge.rs#L42) convention with a private `nvidia_channel_ffi` module containing `include!(concat!(env!("OUT_DIR"), "/nvidia_channel_ffi.rs"));`. Wrap the generated safe functions in device-owner methods. Keep reset attestation, display acknowledgement and fence publication private to the hardware owner. No handwritten unsafe adapters are needed.
3. Initialize before the first retained submission. Keep separate mappings for GR (0), retained Copy (1) and NVDEC (2). Compute and copy subchannels within GR participate in the same GR receipt. Preserve Rust's GR wake gating, exclusions for the shared NVDEC VM, command validation, CPU joins, alias checks, cache barriers and MMIO readbacks. Do not mix an already running ring with a fresh ledger. If using the shared GPU fence ledger, report the fully retired prefix to it, retaining separate engine readiness for scheduling.
4. Serialize hardware submission and shutdown through the existing device owner. The single rank-3 IRQ-save mutex covers each ABI operation only. No lock is held across calls. Hold the Rust publication gate from final validation through commit, PUT readback, doorbell and receipt publication. Serialize observations under that gate. Never wait for hardware while holding the DerpL lock.
5. Exercise the connected driver on Mind after wiring, including wrap, NVDEC, direct and pooled flips, ordinary Ctrl+Alt+Delete shutdown and the host validators. This package has host and cross-build evidence only.

## ABI protocol

All issued identities are nonzero. A zero ticket, sequence, epoch or cookie indicates denial. Preserve the original epoch on every callback. [c_abi.derp](c_abi.derp) defines the 15 exports and the 32-byte Reservation and 48-byte State records.

- `nvc_open(capacity)` accepts 2–512 entries. Use 512 on the current GPU. It requires a fresh or fenced device and zero retained imports. Each successful open starts all cursors at zero and advances the epoch. Epochs, ticket/cookie serials and u32 semaphore values refuse wrap.
- `nvc_import(epoch, tag)` pins one distinct backing including all of its aliases. The low seven bits select one of 128 slots. Rust supplies strictly increasing tags per slot across opens. Call this for BOs as well as display imports. Keep a stable tag while a pitch surface remains physically owned, even if a checkout or client mapping expires. Validate this capacity against the workload before enabling the bridge.
- `nvc_reserve(epoch, q, entries)` reserves one builder per queue. Count the internal completion entry. Write the modular range starting at `first` and ending before `next`. Stage the internal push in the returned byte range relative to the channel's command base. GR uses 32 separate 256-byte slots. CE and NVDEC use one 4096-byte page each. The unpublished builder excludes competing reserves without advancing PUT or the submitted timeline.
- `nvc_attach(epoch, q, ticket, tag)` stages each external backing, including push buffers, indirect commands, aliases, targets and video references. Duplicates are harmless. A failed attachment on this ticket blocks commit until abort. Internal completion-only work can have no external attachments. A later use on another queue retains its own fence.
- `nvc_abort(epoch, q, ticket)` releases only unpublished ranges and staged pins. Join the builder before aborting it. `nvc_commit(epoch, q, ticket)` atomically transfers the range and pins to the reserved sequence. Commit immediately before the first potentially visible operation. A failed commit leaves the builder for abort. After commit any uncertain publication requires fault quarantine, including mismatched PUT or doorbell failure.
- `nvc_complete(epoch, q, sequence, raw_get)` accepts just the next head receipt. First establish all participating semaphore releases and the visibility barrier, then sample fresh USERD GET. GET may pass several boundaries. Report each head in order. Stale, skipped, duplicate and out-of-arc reports leave the range held. A raw modulo value cannot establish its own freshness.
- `nvc_scanout_pin(epoch, tag)` requires no staged uses and full retirement on every queue. Obtain the cookie before UPDATE and retain the old and new pins together. One pin per physical image excludes command attachment. Rust aggregates cloned consumers. Call `nvc_scanout_release(epoch, tag, cookie, acknowledged)` only when the last consumer has acknowledged replacement or blank. Retain both on uncertainty until display stop is established.
- `nvc_unpin(epoch, tag)` consumes the import once its staged, display and queue uses end. Revoke future references first and retry after progress on denial. Rust remains responsible for unmapping, invalidation, fallible frees and recovery. Hardware retirement freezes unpin until requester fencing succeeds.
- `nvc_stop(epoch)` blocks builders, attachment, commits, imports and scanout admission. `nvc_fault(epoch, q)` also freezes that queue's progress. Drain healthy queues, join producers, abort unpublished builders and blank displays. `nvc_begin_retirement(epoch)` transitions only from stopped with no builders, zero display pins and each queue drained or fault-quarantined. It grants permission to start hardware teardown. It does not release faulted work.
- `nvc_finish_reset(epoch, dma_fenced)` requires retirement and the Rust owner's verified requester reset and DMA disable. It cancels retained ranges without fabricating successful completion. Unpin remaining imports before reopening. `nvc_snapshot(epoch, q)` returns mode 0 invalid, 1 running, 2 stopping, 3 retiring or 4 fenced. GET is the software reclaim cursor. PUT and used exclude staged ranges. Fenced snapshots preserve the pre-reset cursors for diagnosis.

## Proof boundaries and verification

DerpL 0.26.0 and Z3 proved **365 verification conditions across 60 functions** with no cache hits. Contracts cover exact ring distance and capacity changes, in-order fence increments, abort preservation, staged-use transitions, reclaim gates, snapshots and retirement predicates. Linear checking enforces consumption of entry, kickoff, import and display leases. There are zero production trust blocks. The proof covers explicit contracts under their preconditions. It does not establish hardware ordering, completeness of the Rust backing list, all interleavings through SDK callbacks or the truth of external attestations.

All nine tests passed with sanitizers and on each Miri seed (1, 7, 42). The five negative fixtures rejected with DL3102 (move), DL3101 (three leaks) and DL4005 (lock inversion). The generated module compiled as no_std Rust 2024 with warnings denied. The linked Rust model checked all 15 exports and 196,608 operations over three queues and eight capacities, including 29,095 commits and 7,365 aborts.

| Release target | .text | .data | .bss | Largest frame | Largest export frame |
|---|---:|---:|---:|---:|---:|
| x86_64-unknown-none, no SSE | 12,823 | 0 | 8,400 | 136 | 104 |
| aarch64-unknown-none | 11,172 | 0 | 8,400 | 144 | 128 |

Bytes measured with clang 23.1.7, `llvm-size -A` and `llvm-readelf --stack-sizes`. Read-only strings add 87 bytes per target. Frames exclude callees. Both archives require `derp_trap`. AArch64 also requires `memcpy` and `memset`.

From the repository root, the following commands reproduce the core checks. The ignored archive also holds `verify.log`, `*-final*.log`, `bindings.rs`, `ffi.h`, `sources.sha256`, per-target section and stack reports, and the linked model harness `model.sh`.

```bash
set -eu
export T="$PWD/target/derpl-verify/nvidia_channel"
export D=/home/crab/Projects/DerpL/bin/derp
export DERP_STD_DIR=/home/crab/Projects/DerpL/std DERP_VERIFY_CACHE_DIR="$T/z3"
mkdir -p "$T/x86_64" "$T/aarch64"
cd kernel/src/nvidia/derpl/nvidia_channel
"$D" fmt --check *.derp compile_fail/*.derp
"$D" check . --target-dir "$T"
"$D" verify . --freestanding --no-alloc --target-dir "$T"
"$D" test . --sanitize --target-dir "$T" -o "$T/suite"
for s in 1 7 42; do "$D" miri --test . --schedule-seed "$s" --target-dir "$T"; done
for f in compile_fail/*.derp; do
    log="$T/${f##*/}.log"
    if "$D" check "$f" -I . --target-dir "$T" >"$log" 2>&1; then exit 1; fi
    grep -F "error[$(grep -o 'DL[0-9]*' "$f")]" "$log"
done
for arch in x86_64 aarch64; do
    flags=""
    if [ "$arch" = x86_64 ]; then flags=--no-sse; fi
    lib="$T/$arch/libnvidia_channel.a"
    "$D" build . --freestanding --no-alloc --lib --release --target "$arch-unknown-none-elf" $flags --target-dir "$T/$arch" -o "$lib"
    llvm-size -A "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -8
done
"$D" emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/bindings.rs"
rustc --edition 2024 --crate-type lib -D warnings --crate-name nvidia_channel_ffi --out-dir "$T" - <<EOF_RUST
#![no_std]
pub mod nvidia_channel { include!("$T/bindings.rs"); }
EOF_RUST
"$D" build . --lib --release --target-dir "$T" -o "$T/libhost.a"
bash "$T/model.sh"
```

## DerpL issues

- This compiler accepts `derp miri --test` and rejects `derp test --miri`. Freestanding target names require the `-elf` suffix used by the kernel build.
- The verifier rejects `old(...)` with DL2001. Transition helpers take explicit prior values tied to the input by preconditions. Separate scalar bounds on ring results let callers use those bounds alongside contracts containing nested function calls.
- A postcondition matching a newly assigned nested `Batch.Building` produced a counterexample with the old empty discriminant. The emitted C writes tag 1. Reservation checks scalar constraints and the executable tests cover the transition. No proof of the nested discriminant update is claimed.
- The permanent linear mutex needs a by-value disposer. Only that dead method omits the stack annotation to avoid the known clang 18 AArch64 spill issue. Every callable helper, test and export has `@max_stack(4096)`.
