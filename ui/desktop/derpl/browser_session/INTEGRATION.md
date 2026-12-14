# Browser session integration

The package is standalone and owns one boot-lifetime session. No Rust, C++ or build wiring is included. The 19 C exports in [c_abi.derp](c_abi.derp) use scalar arguments and six by-value C-layout records. All generated Rust imports are safe functions. Handle zero means absent, rejected or exhausted. Boolean mutations return success. Only the coordinator should hold the opaque handles and producer tickets.

## Coordinator wiring

1. Add `browser_session` to `DERPL_CRATES` in `kernel/build.rs`. The existing helper builds the archive and generates `browser_session_ffi.rs`. Include it privately from OUT_DIR in `kernel/src/derpl_bridge.rs`, following the existing modules. Use the kernel's existing `derp_trap` and compiler memory routines. AArch64 also references `memcpy`.
2. Call `bs_producer_start()` **before** allowing each independent publisher to run. Retain its nonzero ticket through teardown. Reject startup on zero. There are 128 concurrent tickets, independent of the 128 surface slots. On launch failure acknowledge only after confirming that no worker started. Normal early exits may join before shutdown. The terminating compositor is a consumer and must be able to run the retirement path.
3. At native registration call `bs_surface_create(owner, surface, period_ns)`. Keep the returned handle alongside the native ID. Use a nonzero app identity, positive extents and nonzero refresh period. Use hidden initial state until mapping succeeds. `bs_surface_info(h)` returns owner, increasing Z rank and geometry, or owner zero for a stale handle. Use `bs_surface_configure(h, surface)` for the whole committed state, including visibility, minimization, fullscreen, client decorations and workspace transfers. A resize invalidates pending old-size damage. Request a fresh repaint. `bs_surface_destroy(h)` consumes the lease and forgets its timing state. Rust still owns pixels, Arc references, WSI receipts, resource release and fences.
4. Workspace zero starts active. Call `bs_workspace_switch(workspace)` when the seat switches. The module models one active workspace. For multiple outputs the coordinator must project the seat's eligible native windows into that domain. Keep shell, popup and subsurface arbitration in the desktop. `bs_focus(h)` raises an eligible surface. The highest eligible Z rank owns `bs_input_state().focus` for keyboard routing. `bs_pointer_target(x,y)` uses capture first, then half-open global bounds. `bs_capture(h,moving)` requires focus and an empty grab. A move cannot begin fullscreen. `bs_drag_move(h,x,y)` sets the new absolute origin. End with `bs_release_capture(h)`. Changing the winner or workspace clears capture. Diff the old and new seat under owner serialization and deliver loss, releases and gain after leaving the locks. Revalidate queued targets. Do not retain an independent relative grab.
5. Call `bs_frame_request(h, now, input_ns, damage)` for visible, active work. All times are monotonic nanoseconds. Zero input means unsampled. Supply a nonempty half-open local rectangle within the current extent, or the full extent for full damage. Each acceptance issues a strictly increasing global sequence. A pending batch keeps the latest sequence, enclosing rectangle, earliest nonzero input and original deadline. Notify the compositor through the existing epoch/wake path. Preserve mailbox, FIFO, chain and release boundaries in Rust.
6. In `idle_deadline`, pass the existing visibility-filtered renderer time and profile poll interval to `bs_next_deadline(now, renderer, poll_ns)`. Renderer zero disables that source. Suppress inactive frames, retain the exclusive scanout policy, and keep the epoch check around the actual wait. `bs_frame_take(h, now)` returns sequence zero unless due and available. Call when the output can accept the work. Once taken, retain and retry the submission until completion or surface teardown. One frame can be in flight while another coalesces. On actual presentation call `bs_present_complete(h, sequence, now)`. A stale, duplicate or regressing completion returns sequence zero. Record latency only if `sampled`. Skipped intervals advance in constant time and saturate at the unsigned limit. The first request after idle is immediately eligible. The refresh period is fixed for the lease.
7. Invoke `bs_shutdown_begin()` once system shutdown starts, before producer joins and the C++ browser close path. It is idempotent and terminal. It rejects new work and clears routing. Continue processing real completions, destruction and joins. Call `bs_producer_join(ticket)` exactly once per confirmed join. A failed join leaves its ticket outstanding. Check `bs_can_retire_gpu()` before requesting compositor stop in `stop_gpu_services` and at the Rust retirement boundary. Wake the compositor after the last join. Do not wait for a ticket whose only acknowledgement is scheduled after the compositor join. The gate permits beginning GPU cleanup. Still drain fence completions, pending display acknowledgements, painting and native graphics leases before releasing devices.

The session uses `IrqLinearOrderedMutex` at level 2. Shutdown descends to the producer `IrqOrderedMutex` at level 1. No operation reverses this order, invokes external callbacks or waits for a worker inside a lock. All production functions have a 4096-byte stack budget. The linear slots and remaining state initialize to zero. There are no production trust blocks.

## Verification

DerpL 0.26.0 proved **238 VCs across 58 functions**. The seven tests passed under sanitizers and each Miri seed. Four negative fixtures matched the intended diagnostics. The generated Rust module compiled as a no_std Rust 2024 rlib with warnings denied. A separate hosted Rust executable called all 19 exports, including all six record layouts. Its source is under `target/derpl-verify/browser_session/host/smoke.rs`.

| Target | Archive bytes | Text | Data | BSS | Largest individual frame |
|---|---:|---:|---:|---:|---:|
| x86_64, no SSE | 20,286 | 10,330 | 0 | 23,640 | 216 |
| aarch64 | 21,006 | 10,004 | 0 | 23,640 | 224 |

The proof covers generated conditions, including an arbitrary slot in the admission, join and retirement scans, highest eligible rank, grab reconciliation, sequence progression, damage containment, deadline bounds and latency subtraction. Affine/linear checks and lock ordering are compiler checks. A successful retirement scan requires closed admission and zero outstanding tickets at every slot. The caller must register every producer and acknowledge only real joins. External thread termination, hardware, scheduling fairness, foreign resource lifetimes and entire OS shutdown are outside this proof. After wiring, run the shared desktop workflow on Mind and an available Spark from the same revision, exercise focus loss during a drag and verify normal shutdown through host validation.

Run from the repository root.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/target/derpl-verify/browser_session"
mkdir -p "$V/x86_64" "$V/aarch64"
export TMPDIR="$V"
cd derpl/browser_session
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_move.derp) code=DL3102 ;;
        */leak.derp) code=DL3101 ;;
        *) exit 1 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libbrowser_session.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libbrowser_session.a"
for lib in "$V/x86_64/libbrowser_session.a" "$V/aarch64/libbrowser_session.a"; do
    size "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod browser_session { include!("ffi.rs"); }' > "$V/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/check.rs" --out-dir "$V"
```

## DerpL issues

- The verifier did not carry the outer nonzero ticket check into a mutex closure. It supplied a zero counterexample at the call to `acknowledge`. The live guard now runs inside the closure.
- Z3 reported postcondition failures for nested calls in the initial `merge` and `vsync` expressions. Explicit checked increment and an explicit remaining-interval saturation branch proved the same bounds. The deadline scan uses a while loop with an explicit lower-bound invariant because a range loop lost that fact.
- The verifier reports some mutex wrappers as having no generated conditions and SDK bodies outside the verification scope. The tests exercise the actual wrappers, including racing join acknowledgements and concurrent paints. No SDK changes, trust exemptions or unresolved build failures were required.
