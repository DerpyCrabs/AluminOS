# Wi-Fi station integration

Standalone Wave 4 package for the single station and link zero used by WifiBoot. It tracks one PTK and one active GTK, each with 16 TID floors. GTK index 0–3 is independent of the pairwise/group selector. Key bytes, frame parsing, cryptography, DMA buffers and firmware transactions stay in Rust.

## Coordinator wiring

1. Add `wifi_station` to [DERPL_CRATES](../../kernel/build.rs#L275). The shared builder emits the archive and `wifi_station_ffi.rs`. Follow [dma_rings_ffi](../../kernel/src/derpl_bridge.rs#L31) for a private include, safe wrappers and a crate-visible alias for `BaBinding`. The existing trap, memcpy and memset satisfy the external symbols. No separate runtime or per-machine selection is required.
2. Keep the station owner across both callers of [authenticate_selected](../../kernel/src/iwlwifi_device.rs#L794) and [poll_association](../../kernel/src/iwlwifi_device.rs#L1060). Rank 3 protects station phase, airtime and BA state. Rank 2 holds the linear association and key slots. Serialize multi-call operations in the device service loop. Return from DerpL before firmware I/O, waits, allocation, callbacks or calls into dma_rings. Never enter from a lower-ranked lock.
3. Capture **the original epoch** on requests, RX work, timeouts and completions. A raw on-air frame has no software epoch. Drain or fence old rings, commands and untagged notifications across reassociation. Preserve existing status, peer, BSSID, frame-type and length checks. Reject events from another attempt before mutating Rust state.

## Call sequence

- Call `wst_begin(bssid, now, deadline)` before reserving airtime. Pack the six MAC octets in network order in the low 48 bits. Use monotonic absolute times in one unit, with deadline equal to reservation expiry. Zero means rejected or exhausted. A successful begin advances the epoch without wrap. `wst_phase(epoch)` returns 0 Idle, 1 Authenticating, 2 Associating, 3 Handshaking, 4 Authorized, 5 Disconnecting or `u32::MAX` for an epoch mismatch. Call `wst_authenticated` on validated authentication and association request submission. Call `wst_associated` on a matching successful response with AID 1–2007. Keep retry and handshake timers separately, check their captured phase and epoch.
- Pass the four decoded little-endian reservation words to `wst_notification` after epoch and time. True means the notification was consumed. Only status and start both equal to 1 activate it. A matching stop is terminal. Call `wst_associated_beacon` with a validated beacon's transmitter and BSSID. Only true requests REMOVE. Eliminate the competing unconditional REMOVE. Track a failed removal in Rust until acknowledged or fenced. `wst_expire` consumes the deadline once. A notification or beacon can also observe expiry. On an abort, settle outstanding airtime in Rust before finishing.
- After validating M1 and preparing M2, record the EAPOL replay counter with `wst_m1`. On verified M3 call `wst_m3(epoch, replay, ptk_serial, gtk_serial, gtk_index, rsc)` before sending M4. Decode the RSC as little-endian 48 bits. Cache and resend M4 for an identical M3 without invoking installation again. Call `wst_authorize` with the M3 replay value and confirmed M4, PTK and GTK success. Publish the network only after true. On partial failure or timeout, retire firmware state and disconnect. The module cannot undo device commands.
- Use strictly increasing nonzero 64-bit generations per role across the module lifetime. A new serial must represent genuinely new key material. The module cannot compare key bytes. On a confirmed independent change use `wst_rekey(epoch, group, previous, serial, index, rsc)`. Fence old RX and drain BA sessions before PTK replacement. PTK requires index and RSC zero. A GTK rotation retires the previous GTK. Simultaneous overlapping GTKs are outside the current single-GTK adapter. Keep unchanged keys on their existing generations. Never relabel a retransmission to obtain a fresh floor.
- Use `wst_floor` to seed reorder windows. A return of `u64::MAX` means invalid. Route ordinary, aggregated and ordered RX through `wst_rx` once per complete authenticated MPDU in delivery order, before exposing payloads. Validate split aggregate identity, contiguous indices and final marker first. Use TID 0 for non-QoS. Preserve the original role, serial and key index. The station floor is authoritative. Do not copy the reorder floor over it or pre-advance it on arrival. Queue an accepted delivery once if backpressured.
- Call `wst_ba_reserve(epoch, tid)` before firmware ADD. Only a nonzero ticket authorizes a new command. On a retry inspect `wst_ba_lookup(epoch, tid)`, which atomically returns a 16-byte C record with u64 ticket and u32 baid. Zero ticket means absent or invalid. Nonzero ticket with ID 32 means pending. For an identical live request reuse the response. A changed negotiation requires teardown. Record a validated ID 0–31 with `wst_ba_bind`. Use the ID as the dma_rings session and the ticket as its monotonically increasing epoch. Require successful reorder open before a positive response. Resolve an ambiguous or conflicting allocation through firmware reconciliation or reset, preserving the pending ticket meanwhile.
- On DELBA, drain and close the corresponding reorder window and confirm hardware removal before `wst_ba_release(epoch, tid, ticket, baid)`. Pass 32 only for a definitively unallocated reservation. For roam, errors or shutdown, call `wst_disconnect` first. Walk TIDs 0–15 with `wst_ba_lookup`. Late ADD completions can still bind during teardown. Resolve pending tickets and remove each binding as above. Retain the owner until device keys, timers and airtime are settled. `wst_finish` refuses outstanding tickets and consumes both keys and the association lease. Only then begin a new association.

## Verification

Run from this package directory. The optional proof dump is retained with the other ignored artifacts.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/../../target/derpl-verify/wifi_station"
mkdir -p "$V"/{tmp,x86_64,aarch64,verified}
export TMPDIR="$V/tmp"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V" --dump-smt "$V/verified"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do derp miri --test . --schedule-seed "$seed" --target-dir "$V"; done
for file in compile_fail/*.derp; do
    log="$V/${file##*/}.log"
    if derp check "$file" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    grep -q "$(grep -o 'DL[0-9]*' "$file")" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libwifi_station.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libwifi_station.a"
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
rustc --edition 2024 --crate-type rlib -D warnings --crate-name wifi_station_ffi --out-dir "$V" - <<EOF
#![no_std]
pub mod wifi_station { include!("$V/ffi.rs"); }
EOF
```

DerpL 0.26.0 reported **461 VCs proven by Z3 across 60 functions**. The dump contains 461 conditions. Production sources have zero trust calls. Contracts cover epoch and phase guards, deadline handling, strictly increasing generations, initialization of all 16 floors, exact PN acceptance and preservation on rejection, unique BAID binding and empty-ticket drain checks. Counts include helper functions. Proofs cover the encoded contracts and do not establish end-to-end cryptographic correctness, key provenance, firmware behavior or all schedules. Ten tests passed under sanitizers and each Miri seed. Five negative cases produced their expected DL3101, DL3102, DL4005 or DL4003 diagnostics. The generated Rust compiled unchanged.

| Target | Archive bytes | Text | Data | BSS | Largest frame | Largest exported frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| x86_64 without SSE | 22200 | 10707 | 0 | 640 | 360 | 120 |
| aarch64 | 23888 | 11592 | 0 | 640 | 528 | 128 |

Sizes in bytes from stat, llvm-size and llvm-readelf --stack-sizes. Frames exclude callees. A linked Rust host smoke test exercised all 19 exports with the existing dma_rings library through 64 associations and 1,024 reorder sessions spanning all 32 IDs. Source, binary and results are in `target/derpl-verify/wifi_station/host/`. No kernel wiring, OS boot or physical device test was performed. After integration, verify the same revision on Mind and an available Spark with host validation and normal shutdown. Exercise actual association, BA retries, peer change and teardown on attached supported hardware.

## DerpL issues

- A helper named `replace` verified in isolation but the package test build resolved calls as a two-argument slot operation (DL2002 and DL3004). Renaming it `install_generation` removed the collision.
- The verifier could not establish the deadline postcondition with a mutating expiry call nested in a short-circuit expression. Evaluating expiry separately and explicitly checking the terminal deadline discharged the condition. No solver or standard-library changes were needed.
- The initial scalar-only FFI emitted an unused `use super::*` in the raw module. Returning the atomic BaBinding snapshot makes the import necessary and removes a split-read race. No warning suppression or generated-file edit was used.
- Two hosted static libraries both define `dl_cli_argc` and `dl_cli_argv`. The extra host smoke test used `llvm-objcopy --localize-symbol=dl_cli_argc --localize-symbol=dl_cli_argv` on a temporary dma_rings archive copy. The freestanding station archives export only the 19 station functions and need no such workaround.
