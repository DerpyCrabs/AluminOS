# usb_xhci coordinator guide

Standalone freestanding metadata module for **one** controller. The ABI is in [c_abi.derp](c_abi.derp). Rust retains the hardware, coherent DMA allocation, pins, payloads, barriers, waits and USB protocol checks. No Rust or kernel wiring ships here.

## Wiring

1. Add `"usb_xhci"` to `DERPL_CRATES` in [kernel/build.rs](../../kernel/build.rs#L274). The existing builder emits the archive and `usb_xhci_ffi.rs`. Follow [dma_rings_ffi](../../kernel/src/derpl_bridge.rs#L32) in the kernel bridge. Keep generated types private to the adapter and provide narrow operations through the USB controller's bus boundary. The kernel supplies `derp_trap` and the target memory intrinsics.
2. Select exactly one hardware owner per instance. The Rust [native adapter](../../kernel/src/usb_device.rs#L166) can create several controllers. Separate their state before enabling multiple controllers. Preserve each DeviceId generation and controller identity. Serialize the entire admission, DMA publication, doorbell and publish sequence against event service and cancellation. The rank-4 IRQ controller lock nests the rank-3 linear lease lock. Neither survives a call. Never wait, allocate, perform MMIO or invoke clients under those locks.
3. After successful reset and zeroing the rings, call `xhci_controller_open(command, events)` with distinct nonzero 4 KiB aligned DMA bases. Ring 0 is the command ring. Use indices 1–64 for transfers. Each segment has 256 16-byte entries. This matches the deployed layout, a subset of the generic Rust ring sizes. Preflight capacity before configuring hardware. Do not mix independent Rust and DerpL producer cursors on the same segment.
4. Mirror successful Enable Slot, Address Device and Configure Endpoint via `xhci_slot_enable`, `xhci_slot_address` and `xhci_slot_configure` for slots 1–32. Bind EP0 (DCI 1) after addressing. Mark configured once for non-control endpoints. Use `xhci_ring_bind(q, slot, ep, stream, base)` for DCI 1–31. Supply zero for an unstreamed endpoint or distinct nonzero stream IDs. Bind every stream before use. Reject duplicate bases, endpoints or streams and quarantine any partially published configuration.

## Submission and events

- Preallocate the Rust records and exclusive pins. Call `xhci_submit(q, tds, width)` before any DMA write. A zero first ID rejects the whole batch. Otherwise record each TD owner under `first_id + i`, with zero-based i. IDs never repeat across controller reopen. Each batch has one width in TRBs per TD. Commands use width 1, control uses one TD of width 2 or 3, and bulk/iso can reserve many equal-width TDs. The limit is 254 outstanding TRBs per producer. One batch may be staged per ring.
- Expand the receipt with `xhci_trb_at(plan, offset)` for offsets below `tds * width`. Require valid. Use the returned index and cycle. For `link_after`, write Link at 255 with the ring base, TC and the **old** cycle before exposing index 254. Preserve TD chaining where required. Prepare payloads and remaining entries, use DMA publish barriers and expose the first cycle last. Ring the doorbell and call `xhci_publish(q, first_id)` on success. A stale plan never authorizes writing DMA. On ambiguous publication or doorbell failure quarantine the controller and retain all owners.
- Start the event cursor at 0 with CCS true. Check the volatile event cycle before acquiring DMA and reading the complete event. Call `xhci_event_consume(index, cycle)` once per consumed event. Use its accepted next index and cycle. The event segment includes entry 255. Preserve IP acknowledgement before ERDP/EHB. Freeze on dispatch or acknowledgement failure.
- Validate event type, status, ED, slot, DCI, stream mapping, residual and generation in Rust. Call `xhci_complete(q, ticket, observed)` only for a terminal hardware receipt, supplying the actual final TRB address without DCS. A nonzero return consumes the matching published FIFO owner. Release that completed TD only after any required payload readback. Short control Data still needs Status. Stalls, stopped events, ring-empty notifications and intermediate TRBs never authorize this call. A zero return gives no ownership. Retain the pin and diagnose unexpected rejections. An address reused after a wrap cannot authenticate an old hardware event. Preserve protocol ordering and drain old events before reuse.

## Cancellation and reset

1. Freeze every stream of a running endpoint with `xhci_endpoint_cancel(slot, ep)` before issuing Stop Endpoint. For a hardware halt, record `xhci_endpoint_halted` then `xhci_endpoint_reset` before Reset Endpoint. No normal completion or cancellation pop is accepted while stopping or resetting.
2. Call `xhci_endpoint_quiesced` only after successful Stop/Reset command completion and DMA acquire, or equivalent confirmed Stopped context. Obtain each `xhci_dequeue(q)` and issue Set TR Dequeue Pointer with the correct stream context and ID. Pass the exact normalized address plus DCS to `xhci_endpoint_stopped(slot, ep, dequeue_ptr)` only after the matching successful command. Never acknowledge a stopped transfer event as a command. All bound streams must confirm before the first pop.
3. Drain `xhci_pop_cancelled(q)` per ring until zero. Return each nonzero ID once without success data. Resume with `xhci_endpoint_resume` only after draining all streams, or drop the hardware endpoint and call `xhci_endpoint_disable`. Call `xhci_slot_disable` only after successful Disable Slot and removal of its bindings.
4. On failed stop, ambiguous command or controller shutdown call `xhci_controller_halt()` to enter quarantine. It does **not** certify hardware halt. Retain all DMA, including staged commands. Only call `xhci_controller_reset_confirmed()` after independent whole-controller DMA quiescence, reset and acquire. Drain rings 0–64 through the same pop interface before reopening. If reset fails, stay quarantined indefinitely.

The adapter must adapt [audio stop](../../drivers/usb/src/controller/audio.rs#L188) to advance to the planned tail instead of rebuilding at zero under a live binding. Capture drop and surprise unplug currently rely on drop/Disable Slot fences. This ABI requires the explicit per-endpoint sequence before removal or the confirmed controller reset path. Do not synthesize Set Dequeue acknowledgements from a different command. Keep those paths on their existing independent ownership scheme until migrated together.

## Verification

DerpL 0.26.0 proved **283 VCs across 44 functions**. The contracts cover ring distance, arbitrary admitted offsets, producer and event wrap, batch size, pointer arithmetic, FIFO retirement, transitions and release eligibility. Linear checking enforces consumption of each lease. This proof excludes Rust, hardware ordering, truth of acknowledgements, whole-table correspondence and all possible interleavings. Nine tests passed with sanitizers and under Miri for each seed. Four expected negative diagnostics passed. A separate Rust host executable linked the generated bindings and exercised 1,024 batches, 12,266 TRBs and two cancellations. Both archives export 22 functions. Sizes below are bytes. Frames exclude callees.

| Target | Archive | Text | Data | BSS | Largest frame | Largest export |
|---|---:|---:|---:|---:|---:|---:|
| x86_64 no SSE | 23954 | 12094 | 0 | 402152 | 216 | 168 |
| aarch64 | 24418 | 11658 | 0 | 402152 | 240 | 192 |

Run from this directory. Evidence is under the ignored `target/derpl-verify/usb_xhci/`, including `position.log`, `final-*.log`, `host/smoke.log` and target-specific archives and frame lists.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/../../target/derpl-verify/usb_xhci"
mkdir -p "$V/x86_64" "$V/aarch64"
export TMPDIR="$V"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for s in 1 7 42; do derp miri --test . --schedule-seed "$s" --target-dir "$V"; done
for f in compile_fail/*.derp; do
    log="$V/final-${f##*/}.log"
    if derp check "$f" -I . --target-dir "$V" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        *double*) grep -q DL3102 "$log" ;;
        *leak*) grep -q DL3101 "$log" ;;
        *inversion*) grep -q DL4005 "$log" ;;
        *sleep*) grep -q DL4003 "$log" ;;
    esac
done
derp build . --lib --release --freestanding --no-alloc --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libusb_xhci.a"
derp build . --lib --release --freestanding --no-alloc --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libusb_xhci.a"
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/usb_xhci_ffi.rs"
rustc --edition 2024 --crate-type rlib -D warnings --crate-name usb_xhci_ffi --out-dir "$V" - <<EOF
#![no_std]
pub mod usb_xhci { include!("$V/usb_xhci_ffi.rs"); }
EOF
```

## DerpL issues

- A postcondition matching the newly assigned payload of an inout linear enum after `match move` did not verify, even for the live discriminant alone. Installation relies on linear checking, private construction, conflict rollback and ABI tests. Successful removal has a proved Empty postcondition.
- Z3 could not establish some nested helper results inside compound contracts. Separate scalar bounds, explicit locals and direct distance checks made the obligations tractable. The decreases expression requires a named bound. No production trust statements or compiler changes were used.
- The linear IRQ mutex requires a disposer even for the permanent static table. Its unreachable disposer traps to prevent silently dropping live DMA owners. Verifying that file as an independent entry checks the trap as reachable. Package verification checks the exported entry and imported contract-bearing functions, excluding that uncontracted disposer.

After coordinator wiring, run the same integrated revision on Mind and an available Spark with USB host validation, normal shutdown and physical device checks where present. This standalone verification exercised no OS image or hardware.
