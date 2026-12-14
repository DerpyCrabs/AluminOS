# Win64 window coordinator guide

Standalone package for DerpL 0.26.0. [c_abi.derp](c_abi.derp) defines the 27 exports. [AUDIT.md](AUDIT.md) traces the existing Rust paths. This change contains no kernel wiring.

## Wiring and ownership

1. Add `"win64_window"` to [DERPL_CRATES](../../kernel/build.rs#L275). The shared builder emits the target archive and Rust module, and local-check reads the same list. Include `concat!(env!("OUT_DIR"), "/win64_window_ffi.rs")` in a private module in [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6). Expose typed wrappers. The only unresolved symbols in the release archives are the existing kernel trap and, on aarch64, memcpy.
2. Serialize Rust records and core transitions under one adapter gate. DerpL acquires the window table at level 2, then the queue registry at level 1. Queue-only operations take level 1. Neither lock calls Rust. Do not invoke guest code, wait for a GPU, allocate native windows or call provider callbacks under the gate. Retain class names, titles, styles, procedures, popup owners, DPI, menus, detailed update regions, timers, Vulkan state and GDI resources in Rust. Key records by the exact returned HWND. Stop allocating handles or maintaining a competing root order in Rust.
3. For an admitted live worker call `ww_ensure_queue(pid, tid)` on first USER use, including CreateWindow. Use the complete nonzero TEB TID and nonzero PID. The same pair can register repeatedly. A different PID cannot claim an active TID. Set the TEB marker only on success. Coordinate admission with thread/process exit. Explicit re-registration is allowed for a new worker, so stale callers must never re-register themselves. `ww_has_queue` tests the pair without creating it.
4. Reserve Rust record capacity first. Normalize WS_CHILD links to structural parents, owned popups to desktop roots and message-only windows to `0xfffffffffffffffd`. Store the popup owner separately and validate changes to that graph. Use `ww_create_window(pid, tid, parent, native, bounds, shown)`. Zero means rejection. A native ID of zero is valid for an unbacked window. The 512 slots include pending native releases. Handles begin at 0x10000 and advance by 16 across sessions until exhaustion. `ww_info(h).hwnd == 0` means missing. Info includes effective visibility, depth, owner pair, parent, dirty bit and direct native ownership.
5. The adapter owns newly created native resources until successful create or `ww_bind_native`. Check the session and layout again after each unlocked allocation. Binding rejects zero, an already bound window, a message-only tree, stale handles and IDs owned by live or pending leases. Destroy a rejected fresh allocation once. Never destroy someone else's ID on duplicate input. `ww_hwnd_for_native(0)` and lookups of pending IDs return zero. Borrow the root's presentation ID for a coextensive child. Bind a distinct ID for an independently allocated child surface. Recheck liveness after every USER callback and roll back failed creates through ordinary destruction.
6. Call `ww_destroy_window` for direct removal, `ww_retire_thread` in finish_worker_tid and `ww_retire_process` at process exit, including primary teardown. Return values count destroyed HWNDs, including descendants across owners. Zero selectors are inert. Exit also drops the selected queues, even for workers with no windows. Other workers retain their queues. Under the gate remove all Rust records whose `ww_info` is now absent, including class/title singleton indexes, messages and update records. Recompute wake flags. Release associated timers, GDI and graphics references outside the gate. Keep process class retirement on last exit.
7. Drain `ww_pop_retired_native()` until zero after **every** removal. A nonzero pop transfers exclusive cleanup responsibility to the coordinator. Use a single reliable consumer, remove any old native vector entry, and call `aluminos_window_v1_destroy` once per ID outside locks. Hold the provider installed through the drain. The current provider never recycles IDs. If a provider recycles them, fence reuse through completion of the destroy callback. The FIFO orders descendants before parents within a batch and breaks equal-depth ties by slot. Pending entries occupy their original slots, so retirement never needs a free slot or allocation.
8. After integration exercise the normal Mind and Spark workflow on the same revision. Check popup occlusion, nested CEF resizing, hidden capture, reentrant create cancellation, crash/restart of the Chrome message singleton, queue wakeups and final provider/GPU cleanup. Verify host validation and ordinary shutdown. These require the separate Rust integration.

## ABI behavior

- Mutating bool returns mean accepted. Snapshot old state under the gate for Win32 APIs returning previous values. Bounds contain signed x, y, width, height, client_w and client_h. Pass screen coordinates for roots and parent-client offsets for children. Validate dimensions and frame differences before narrowing. `ww_set_bounds` also sets input eligibility from disabled and transparent styles. Creation defaults to eligible, so apply styles before publication.
- `ww_set_parent` accepts zero or the desktop constant 0x7fff00000001 for a root. It preserves rank and rejects missing parents, cycles and native-backed message trees. Reconcile native presentation roles separately when changing a backed window between root and child. Bounds and ownership bindings are explicit. `ww_next_top(0)` starts desktop enumeration. Pass the previous result to advance and stop at zero. Snapshot handles before invoking enumeration callbacks. Hidden roots remain listed. `ww_set_z_order` accepts TOP, TOPMOST and NOTOPMOST as front, BOTTOM as back and another root as insert-after. There is no separate always-on-top band. `ww_raise` moves to front.
- `ww_set_visible(h, shown, activate)` raises and focuses a shown root only on activation. For ShowWindow pass activate for nonzero native roots excluding commands 4, 7 and 8. Track the prior local WS_VISIBLE style for its return value. Hiding or reparenting clears hidden input targets. `ww_set_foreground` raises a visible root. `ww_set_focus` and `ww_set_capture` are independent. Zero clears each. `ww_input` reads all three. `ww_hit_test_top` picks the first eligible visible backed root in half-open bounds. Rust still resolves child targets, capture routing and nonclient hit tests.
- `ww_subsurface_clip` intersects signed half-open rectangles. Empty results are all zero. `ww_subsurface_layout` shifts and clips at every parent and returns the owning root native ID, client-relative rect and chain visibility. Zero root means no anchor. Visibility and empty area are independent. Keep the leaf's own size for allocation.
- Each of 512 queues holds 16 directed thread messages. `ww_post_thread_message` yields 0, 1444 for absent TID or 1816 for full. Signal waiters only on success. `ww_peek_thread_message` takes an initialized exclusive Rust Message output and an optional removal flag. Keep guest addresses out of output arguments. Keep filtered HWND messages, WM_QUIT rules and detailed paint regions in Rust. Coordinate ordering if merging the two sources. Set `ww_set_dirty` on paintable invalidation and clear only at full validation. `ww_get_queue_status` reports QS_POSTMESSAGE and visible QS_PAINT, current bits high and new bits low. Reading consumes freshness for both reported categories. Cache unrequested changes in the adapter for masked calls.

## Verification

The package check proved **234 VCs across 54 functions**. Standalone checks proved 66 VCs over 6 functions in rules, 41 over 7 in geometry, 104 over 20 in queues and 302 over 66 in windows. Counts overlap. All 11 sanitizer tests and all 11 tests on each Miri seed passed. Five negative fixtures matched their diagnostics. The generated Rust module compiled under no_std with warnings denied. A separate hosted Rust smoke check exercised all six record layouts and compared 5,000 mixed Z-order transitions with a vector model.

| Release archive | .text | .rodata | .data | .bss | Largest frame |
|---|---:|---:|---:|---:|---:|
| x86_64-unknown-none-elf, no SSE | 14,293 | 96 | 0 | 295,000 | 136 |
| aarch64-unknown-none-elf | 14,596 | 96 | 0 | 295,000 | 160 |

Bytes from llvm-size -A and llvm-readelf. Berkeley size includes the 96 read-only bytes in text. Both frame maxima are ww_info and exclude callers. Production sources contain zero trust blocks. The static lease table uses paired zero-initialized arrays. Thread creation and allocation occur only in hosted tests.

[Rules](rules.derp) proves an interval rotation is injective for any distinct pair of ranks, zero stays excluded and no survivor keeps the removed final rank. Insertion appends a fresh rank before rotation. Candidate selection in [windows](windows.derp) proves an empty slot cannot yield an HWND and a selected handle belongs to its live slot. Roots are a filtered projection of this order. Every certified parent edge decreases depth by one. The path induction step preserves starting depth as hops plus remaining depth, excluding return to the same node within the 512 bound. [Geometry](geometry.derp) proves exact intersection and widened saturation. These are local contracts and induction steps. Table-wide iteration, lifecycle interleavings, Rust callbacks and physical destruction also depend on implementation and integration tests. Reparenting and bulk retirement can take quadratic work under IRQ masking. Measure worst-case latency on device before production rollout.

## DerpL issues

- A three-variant linear Slot matched inside the by-value Table destructor generated a 20,488-byte x86_64 frame and failed DL5004. The emitted C copied the slot array and retained a trapping default case. Two paired two-variant arrays with consuming if-let loops pass the same 4096-byte limit. No compiler or stdlib changes were needed.
- DerpL 0.26 rejects a module constant as the left operand in a subtraction decreases clause (DL2002). Binding the bound to a local and retaining its equality in the loop invariant works. The verifier also needed an explicit retired-count bound for the scan. Package and per-file verification select different function sets, so run both.

## Reproduction

Run from the AluminOS root. Retained artifacts, including the optional hosted smoke source, are in the ignored verification directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
export V="$PWD/target/derpl-verify/win64_window"
mkdir -p "$V/x86_64" "$V/aarch64"
export TMPDIR="$V"
cd derpl/win64_window
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
for part in rules geometry queues windows; do
    derp verify "$part.derp" --freestanding --no-alloc --target-dir "$V"
done
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/${f##*/}.log"
    if derp check "$f" -I . --target-dir "$V" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_move.derp) code=DL3102 ;;
        */forge.derp) code=DL2001 ;;
        *) code=DL3101 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libwin64_window.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libwin64_window.a"
for lib in "$V"/*/libwin64_window.a; do
    llvm-size -A "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod window { include!("ffi.rs"); }' > "$V/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/check.rs" --out-dir "$V"
```
