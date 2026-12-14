# Win64 registry integration

The standalone package owns key topology, linear dynamic handles, watch registrations and snapshot generations. The coordinator owns the kernel changes. [c_abi.derp](c_abi.derp) defines the 13 exports. [AUDIT.md](AUDIT.md) traces the existing Rust paths.

## Coordinator wiring

1. Add `"win64_registry"` to [DERPL_CRATES](../../kernel/build.rs#L275). Include `concat!(env!("OUT_DIR"), "/win64_registry_ffi.rs")` in a private module in [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6). Export safe typed calls and alias KeyInfo to avoid name collisions. Reuse derp_trap and the kernel memcpy. Reserve 0x574b00000001 through 0x574bffffffff for HKEYs and pass all 64 bits.
2. Keep normalized names, class strings, timestamps, values, guest copies and ALRG encoding in Rust. Intern each nonempty, normalized path component as a collision-free nonzero u64. Keep IDs stable for the lifetime of the name. Key payloads by node_id. Serialize all paired Rust and DerpL changes, including event adoption and snapshot capture, under one adapter gate. Stage fallible work first. Apply the prepared payload after a successful metadata call before releasing the gate. Do not retain the old handle or watch tables as additional publishers.
3. Route [Win32 operations](../../kernel/src/win64_registry.rs#L144), [Nt operations](../../kernel/src/win64_shell_net.rs#L205), NtClose, rename and tree deletion through the same gate with the actual nonzero PID. Normalize generic access and WOW64 view flags in Rust and enforce backing ACLs there. Walk multi-component paths one edge at a time, closing transient handles. A multi-edge operation can leave earlier creates visible on later failure. Reject unsupported transaction requests before calling the module. The ABI has no transaction commit or rollback operation.
4. Pin an event for each synchronous or asynchronous registration. Supply a globally resolvable nonzero event handle, using a retained private duplicate if guest handles are local or closeable. On failed admission release the pin without resetting the event. On success reset the validated event before unlocking. Serialize draining with this gate. After mutation, close or process retirement, pop until zero, transfer pins to the delivery path and signal outside all locks. Block for synchronous completion only after unlocking. Keep each pin through successful delivery and handle any delivery failure in the adapter. Retire a PID after closing admission and before destroying its events. A root close completes that PID's watches but preserves the root.
5. Preflight restored trees against capacity and depth. At a quiescent session boundary drain signals, retire outstanding leases, persist dirty state and call wreg_clear_session. Rebuild under the gate from parent to child and close temporary leases. Map offsets 0, 1, 2, 3 and 5 to existing ALRG hives. Provide storage for offsets 4, 6 and 7 or reject those hives in the adapter. Mark a successfully restored baseline persisted before making any upgrades that should be saved.
6. Capture bytes and wreg_epoch together under the gate. Use a single ordered persistence writer. Publish a complete durable replacement outside the gate, then call wreg_mark_persisted with the captured epoch only after successful publication. A stale acknowledgement returns false and leaves current state unchanged. Retry dirty snapshots and propagate I/O errors through flush and shutdown. An epoch check alone cannot stop two independent file writers from overwriting one another.

## ABI contract

All scalars use the widths in [c_abi.derp](c_abi.derp). KeyInfo is a 48-byte C record with alignment 8. Check error before using hkey, node_id, access, watch_gen, created or pending. Status codes are 0 success, 2 missing, 5 denied, 6 invalid handle, 8 capacity or counter exhaustion, 87 invalid argument, 183 name collision and 1018 pending deletion.

| Entry after wreg_ | Contract |
|---|---|
| open_key(pid, parent, name, access, create) | Returns KeyInfo. Zero name reopens the same node. A nonzero name requires CREATE_SUB_KEY for create-or-open or ENUMERATE_SUB_KEYS for open. Grants must be subsets of the parent's rights. Roots grant up to 0xf003f. |
| resolve(pid, hkey, need) | Returns KeyInfo. Need zero inspects lease metadata including pending tombstones. Use nonzero QUERY_VALUE, ENUMERATE_SUB_KEYS or another actual requirement for payload access. |
| close_key(pid, hkey) | Consumes one exact dynamic alias. A predefined HKEY in either canonical form remains usable. |
| retire_process(pid) | Returns the number of leases consumed, also completing that PID's root watches. Zero PID is a no-op. |
| mutate(pid, hkey, change) | Commit one prepared ATTRIBUTES (2) or LAST_SET (4) mutation with SET_VALUE, or SECURITY (8) with WRITE_DAC. Further security policy belongs to Rust. Structural calls produce NAME (1) themselves. |
| rename_key(pid, hkey, name) | DELETE required. Renames within the same parent. Same-name success leaves epoch unchanged. Roots cannot be renamed or removed. |
| delete_key(pid, hkey, recursive) | DELETE for leaves. Recursive deletion additionally requires ENUMERATE_SUB_KEYS, QUERY_VALUE and SET_VALUE. Unlinks the selected key including descendants, completes their watches and notifies the parent. Open aliases retain their identity until final release. |
| watch(pid, hkey, subtree, filter, event_handle) | Requires NOTIFY and at least one of bits 1, 2, 4, 8. Accepts the existing 0x10000000 modifier. Registrations have process lifetime here. Each successful dynamic registration updates watch_gen to the latest ticket on that lease. |
| pop_signal_event() | Returns the oldest ready registration's event, or zero. Distinct registrations for the same event each produce one delivery. |
| epoch(), dirty(), mark_persisted(snapshot) | Return current u64 epoch, dirty flag and exact-generation acknowledgement respectively. |
| clear_session() | Returns false if dirty, in use, undrained or unable to advance the epoch. Success clears dynamic topology and advances the clean baseline without rewinding the handle or registration serial. |

## Invariants and limits

* The IRQ linear mutex at level 2 encloses the topology and leases. The IRQ watch mutex at level 1 is terminal. Only pop enters it independently. No guest calls, waits or allocation occur under either lock.
* The first eight of 1,024 node slots are permanent roots. Fresh node IDs are the creation epoch plus eight. A child always has depth one greater than its parent, bounded by 128. Rename cannot change the parent. Delete evaluates watch membership and marks descendants while the links are intact, then detaches pending nodes. Reclamation requires zero references.
* Up to 512 dynamic leases and 256 armed or ready watches coexist. Each accepted watch reserves its own delivery slot. Matching latches readiness until pop, so saturation can reject registration but cannot drop an accepted wake. Oldest-ready selection prevents a repeatedly reused slot from starving older ready events. The guarantee ends at pop. Delivery to a live event and eventual draining are Rust obligations.
* Fixed scans run with interrupts masked. Recursive deletion can walk the depth bound per node and watch. Measure worst-case latency on hardware before expanding the limits.

## Verification

DerpL 0.26.0 proved **129 VCs across 35 functions** for the package. Individual entry checks proved 41 VCs across 8 functions for rules, 73 across 22 for watches and 164 across 51 for registry. Counts overlap. These are generated obligations for the stated contracts, including issuance bounds, rights, depth, refcount release, epoch advancement and event conservation across repeated hits and drains. They do not prove whole-table reachability, schedule fairness or external event delivery. Production files contain zero trust blocks.

All 12 tests passed under sanitizers and on each Miri seed 1, 7 and 42. Four negative fixtures failed with the expected ownership and rank diagnostics. The generated no_std Rust module compiled with warnings denied. A host-linked Rust smoke executable exercised all 13 exports including a 64-bit event round trip. Guest integration and hardware runs require coordinator changes.

| Target | Archive bytes | Text | Data | BSS | Largest individual frame |
|---|---:|---:|---:|---:|---:|
| x86_64 no SSE | 19,648 | 10,560 | 0 | 88,136 | 216 |
| aarch64 | 19,512 | 9,576 | 0 | 88,136 | 224 |

Run from the AluminOS root. Build products and logs belong under the ignored target directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
T="$PWD/target/derpl-verify/win64_registry"
mkdir -p "$T/x86_64" "$T/aarch64"
export TMPDIR="$T"
cd derpl/win64_registry
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$T"
for part in . rules.derp watches.derp registry.derp; do
    derp verify "$part" --freestanding --no-alloc --target-dir "$T"
done
derp test . --sanitize --target-dir "$T" -o "$T/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$T"
done
for f in compile_fail/*.derp; do
    log="$T/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_close.derp) code=DL3102 ;;
        */leak.derp) code=DL3101 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/libwin64_registry.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/libwin64_registry.a"
for lib in "$T"/*/libwin64_registry.a; do
    stat -c '%n %s' "$lib"
    llvm-size "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod registry { include!("ffi.rs"); }' > "$T/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$T/check.rs" --out-dir "$T"
```

## DerpL issues

* Package and individual entry verification report different sets of obligations. Run all four entries and report them separately.
* With a level-2 IrqOrderedMutex fixture invoking wreg_close_key from its callback, the expected DL4005 was followed by spurious DL2001 unknown specialized with-method diagnostics in registry.derp. The standalone package checks and builds cleanly. The committed equal-rank fixture exercises reentry at level 1 and isolates DL4005. The original diagnostic is retained in `target/derpl-verify/win64_registry/reentry-level2-cascade.log`.
* Z3 needed explicit preservation of the epoch across the mutable grant call. Passing the pre-call epoch and serial and specifying their postconditions discharged the obligations without assumptions or trust. No stdlib changes were needed.
