# Linking dma_rings

Standalone candidate. Rust still owns DMA memory, wire parsing, barriers, interrupt routing, wakeups and payload lifetime. DerpL holds only descriptors and handles. The static inventory covers one NVMe controller, 16 namespace channels, one Wi-Fi device and 32 RX sessions. Do not share an index between unrelated devices.

## Build and binding

Add a `build_derpl_crate(&derp, root, &out_dir, derp_target, no_sse, "dma_rings")` call beside the others in [kernel/build.rs:279–292](../../kernel/build.rs#L279). Reuse the target mapping, cache and generated `OUT_DIR/dma_rings_ffi.rs`. The two freestanding archives reference `memcpy`, `memset` and the existing [derp_trap](../../kernel/src/derpl_bridge.rs#L25). In that bridge include the generated Rust 2024 module and expose typed calls through the NVMe driver's host interface. The Wi-Fi kernel adapter can call the bridge directly. Keep one native link and one authoritative state machine for each queue.

```rust
mod dma_rings_ffi {
    include!(concat!(env!("OUT_DIR"), "/dma_rings_ffi.rs"));
}
```

All 25 exports have safe Rust signatures. A public module compiled with `#![no_std]` and `-D warnings`. For a private module during staged integration, follow the adjacent unused-item policy. Restrict fenced stops to the controller/device owner. A safe FFI call cannot establish that a device stopped DMA.

## C ABI

C23, natural layout on both 64-bit targets, all values passed and returned by value. Include `<stdint.h>`, `<stddef.h>` and `<stdbool.h>`. Generate the header with `derp emit-h` into the build directory. The five record sizes in declaration order are 32, 24, 40, 40 and 24 bytes.

```c
typedef struct NvmeReceipt {
    uint64_t tag, sector;
    uint32_t sectors;
    uint16_t cid, sq_index, tail, cq_head;
    bool phase, fault;
} NvmeReceipt;
typedef struct Ticket { uint64_t sequence; size_t slot, channel; } Ticket;
typedef struct RxState {
    uint64_t last_pn;
    size_t head, count, queued;
    bool active;
} RxState;
typedef struct RxFrame {
    uint64_t tag, pn, timestamp;
    size_t sn;
    bool deliver;
} RxFrame;
typedef struct TxReceipt {
    uint64_t tag;
    uint16_t cursor, tfd, packet, sn;
    uint8_t frames, ack;
    bool cancelled;
} TxReceipt;

bool dma_nv_open(size_t q, uint64_t epoch, size_t depth);
NvmeReceipt dma_nv_submit(size_t q, uint64_t epoch, uint64_t tag, uint64_t sector, uint32_t sectors);
bool dma_nv_publish(size_t q, uint64_t epoch, size_t tail);
NvmeReceipt dma_nv_complete(size_t q, uint64_t epoch, size_t index, bool phase, size_t sqid, size_t sq_head, uint16_t cid);
bool dma_nv_stop(size_t q, uint64_t epoch, bool fenced);
NvmeReceipt dma_nv_drain(size_t q, uint64_t epoch);

bool dma_block_open(size_t ch, uint64_t epoch, size_t depth, uint64_t capacity, uint32_t limit);
Ticket dma_block_submit(size_t ch, uint64_t epoch, uint32_t op, uint64_t sector, uint32_t sectors);
Ticket dma_block_take(size_t ch, uint64_t epoch, bool peek);
bool dma_block_finish(size_t ch, uint64_t epoch, Ticket t);
Ticket dma_block_poll(size_t ch, uint64_t epoch, bool peek);
bool dma_block_close(size_t ch, uint64_t epoch);

bool dma_rx_open(size_t id, uint64_t epoch, size_t tid, size_t head, size_t size, uint64_t last_pn);
RxState dma_rx_state(size_t id, uint64_t epoch);
uint32_t dma_rx_insert(size_t id, uint64_t epoch, size_t tid, RxFrame f, size_t nssn);
bool dma_rx_release_to(size_t id, uint64_t epoch, size_t nssn);
bool dma_rx_expire(size_t id, uint64_t epoch, uint64_t now, uint64_t timeout);
bool dma_rx_close(size_t id, uint64_t epoch, bool discard);
RxFrame dma_rx_pop(size_t id, uint64_t epoch);

bool dma_tx_open(size_t lane, uint64_t epoch, uint16_t queue, uint16_t cursor);
TxReceipt dma_tx_submit(size_t lane, uint64_t epoch, uint64_t tag, uint16_t sn, uint8_t frames);
bool dma_tx_publish(size_t lane, uint64_t epoch, uint16_t next);
size_t dma_tx_report(size_t lane, uint64_t epoch, uint16_t queue, uint16_t next, uint16_t base, uint64_t bitmap);
bool dma_tx_stop(size_t lane, uint64_t epoch, bool fenced);
TxReceipt dma_tx_pop(size_t lane, uint64_t epoch);
```

## Ownership and serialization

Choose a strictly increasing nonzero epoch per index on open. Reject exhaustion. Preserve the epoch captured with each event through callbacks. Flush old notifications and clear DMA rings before reopening. Finite on-wire identifiers cannot distinguish a duplicate delayed for an entire sequence cycle. Zero tag or sequence is the empty/rejected sentinel. Keep a unique Rust owner for each live handle. Never pass an address as a substitute for a pin.

DerpL serializes individual calls with IRQ save/restore. NVMe pairs use rank 4 and may acquire the rank 3 shared pin bitmap. Block channels use rank 3, TX rank 2 and RX rank 1. No lock spans a return to Rust. Preserve exclusive queue ownership across multi-call publication, including doorbell success and the corresponding publish call. Keep IRQ callbacks from consuming a completion in that gap. The existing exclusive device service path can serialize those operations. Execute host notifications, allocation, waits and payload processing outside the DerpL locks.

### NVMe and block

1. Replace [Pair](../../drivers/nvme/src/queue.rs#L24) metadata in admin and every [IoQueue](../../drivers/nvme/src/controller.rs#L117). Use hardware QID 0 for admin and 1–16 for I/O. Depth is 2–65536. Capacity is the smaller of depth minus one and 64, or one for admin. Initial CQ index is zero with phase true. Keep Rust namespace validation, demand reserves, PRP translation and conflict checks across paths bypassing the channel.
2. Before any DMA write obtain an exclusive pinned owner. Its tag's low 16 bits identify a controller-wide pool index, upper bits identify its generation. Reserve distinct indices for admin and flush too. Pass sector and length in 512-byte sectors, or both zero for non-data commands. On admission, store the Rust owner by tag, select the I/O PRP/request slot with `cid & 63`, encode CID and write SQ entry `sq_index`. Keep admin scratch separate. After the platform publish barrier and successful doorbell, call `dma_nv_publish` with the last tail for that batch. On failure freeze all pairs. Never roll back a possibly visible command.
3. At [admin completion](../../drivers/nvme/src/controller.rs#L274) and [I/O completion](../../drivers/nvme/src/controller/io.rs#L914), inspect phase, issue the DMA acquire barrier, read the CQE and pass the actual index, phase, SQID, SQHD and CID. Zero tag with fault means poison and reset. Zero without fault gives no receipt. Otherwise use the returned next CQ head and phase, preserving CQ acknowledgement and status handling. Retain the Rust request through any fallible readback/ack and quarantine it on error. Keep external ownership transitions and new submissions serialized.
4. Call stop with false on failure or cancellation. Only after [disable](../../drivers/nvme/src/controller.rs#L226) confirms CC.EN clear, RDY zero and acquire, stop every pair with true and drain each to zero. Release each tag exactly once. Failed quiescence retains **all** Rust resources even through Drop. Preserve cancellation identities without fallible allocation after drain. Reopen with a higher epoch after clearing the ring.
5. Map [channel.rs](../../drivers/nvme/src/channel.rs#L23) pairs to channels 0–15, depth 1–64. Capacity and per-request limit are in sectors. Operations 0, 1, 2 mean read, write, flush. Flush takes two zeros. Keep Rust payload slots under the existing channel lock, reserve before installing the payload and notify after unlocking. Take with peek for readiness and without peek to start. Independently validate the finished result and ticket, then commit done. Notify both completion and newly eligible work. Poll with peek for prepare-wait and without peek to consume. A zero sequence means no slot or work. On failure close the channel and wake both parties. Closing drops CPU scheduling metadata only. Overlapping requests can now be admitted up to depth. Execution waits for older conflicts to finish.

### Wi-Fi

1. Route [BAID allocation and releases](../../kernel/src/iwlwifi_device.rs#L943) by station, key generation, TID and BAID to a stable session index 0–31. Supply TID 0–15, SN 0–4095 and window 1–256. Preserve the authenticated 48-bit PN floor across BA restarts under the same key. Submit one **complete MPDU** per handle. For software and hardware A-MSDUs, validate subframe identity, consecutive indices and final marker in Rust and retain a descriptor chain. Drop incomplete groups on teardown. Keep each underlying RX buffer pinned or replenish it with a different buffer before [recycling](../../kernel/src/iwlwifi_device.rs#L459).
2. Pass the original monotonic arrival timestamp, `deliver=false`, and NSSN or 4096 for no firmware hint. Insert returns 1 for accepted, 0 for rejected with caller retaining ownership, 2 for drain then retry. Pass valid BAR/FRAME_RELEASE NSSNs to release, and use the same clock units for expiry. Drain output after every operation before processing another event. Release and expire return false on stale, unavailable or inapplicable input. Retry an event blocked by pending output after draining. Close either flushes or discards held handles. Reopen only after draining. Pop until tag zero with one ordered consumer per session. Deliver true transfers an ordered MPDU to the sink. Deliver false returns a replay or discarded handle for recycling. Preserve a popped but backpressured delivery in Rust. Mirror `last_pn` from state before leaving the session.
3. Initialize data lane 0 and serialized management lane 1 from [queue assignment](../../kernel/src/iwlwifi_device.rs#L1649) with firmware queue 1–511 and the initial 16-bit scheduler cursor. Reserve before writing DMA. Use returned cursor, TFD and packet indices. Data supports 512 outstanding packet slots and 1024 TFDs. Management uses one packet and 128 TFDs. Supply the actual 12-bit MAC SN and nonzero frame count. Doorbell the last cursor plus one modulo 65536 and publish that next value after success.
4. At [TX notification handling](../../kernel/src/iwlwifi_device.rs#L402), validate exact lengths and version before decoding. Submit the full exclusive next scheduler cursor only for an ownership-returning report. Confirm firmware cursor width on hardware before enabling this path. If the device provides a truncated index, obtain independent generation evidence first. Use base 4096 and bitmap zero for the current TX_RSP and compressed BA parsers. If a separate MAC bitmap is available, bit zero refers to base SN. Report returns newly retired descriptor count. Pop to tag zero, adding the returned frame count once. ACK values 0, 1, 2 mean unknown, set, clear. They never authorize reclamation. Stop false freezes new work. Already reported completions remain available. Stop true after a proven device DMA fence makes the remaining pops cancelled.

## Verification

Run from the module directory with the specified compiler and standard library. The output directory is ignored.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
T="$PWD/../../target/derpl-verify/dma_rings"
mkdir -p "$T/x86_64" "$T/aarch64"
derp fmt --check .
derp check . --target-dir "$T"
derp verify . --target-dir "$T"
derp test . --sanitize --target-dir "$T" -o "$T/suite"
for s in 1 7 42; do derp miri --test . --schedule-seed "$s" --target-dir "$T"; done
for f in compile_fail/*.derp; do
    log="$T/${f##*/}.log"
    if derp check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        *inversion*) grep -q DL4005 "$log" ;;
        *sleep*) grep -q DL4003 "$log" ;;
        *) grep -q DL3101 "$log" ;;
    esac
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/libdma_rings.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/libdma_rings.a"
for lib in "$T"/*/libdma_rings.a; do size "$lib"; llvm-readelf --stack-sizes "$lib" | sort -nr | head -4; done
derp emit-h . --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.h"
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
rustc --edition 2024 -D warnings --crate-type=rlib --crate-name dma_rings_ffi --out-dir "$T" - <<EOF
#![no_std]
pub mod dma_rings { include!("$T/ffi.rs"); }
EOF
```

DerpL 0.26.0 proved 246 VCs across 49 functions. The package verifier includes contract-bearing helpers and entry points. Some bodies have no generated conditions and imported uncontracted bodies are outside that proof. Permanent linear tables have SDK-required fail-stop destructors. Z3 covers the stated arithmetic, phase, range, window conservation and reclamation contracts. It does not prove Rust lifetimes, all interleavings, firmware semantics or hardware barriers. All 18 tests passed under sanitizers and each Miri seed. Four negative cases failed as expected. A linked Rust host smoke test exercised all four APIs including 65,539 commands through a 16-bit CID wrap.

| Target | text | data | bss | Largest static frame | Largest exported frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 | 21884 | 0 | 771056 | 3096 | 200 |
| aarch64 | 17876 | 0 | 771056 | 3104 | 224 |

Sizes are bytes. The largest frame belongs to the static Queue constructor. Frame sizes exclude callees. Logs, proof details, archives, bindings and disassembly are under `target/derpl-verify/dma_rings/`. After Rust wiring, verify the same integrated revision on Mind and an available Spark, including host validation and normal shutdown. Exercise physical device paths separately. No OS image or hardware was exercised by this standalone module.
